//! Standalone custom model providers: configuration, multi-key rotation, `/models` discovery, and inference.

pub(crate) mod adapters;
mod bridge;
mod client;
mod detect;
mod fetch;
mod store;

use std::sync::{Arc, OnceLock};

use tokio_util::sync::CancellationToken;
use url::Url;

use crate::{
    Error, Result,
    calls::CallRecorder,
    model::{CatalogModel, ModelInvocation},
    provider::ProviderStream,
};

pub use adapters::ProtocolKind;
pub use bridge::{
    CustomProviderView, DetectModelsView, DetectionView, FetchedModelView, ModelDetectionView,
    ProviderCreateResult, ProviderKeyView, ProviderModelView, Providers, ProvidersSnapshot,
};
pub(crate) use fetch::FetchedModel;
pub(crate) use store::{
    AddModelInput, CustomProviderSnapshot, ProviderKeySnapshot, ProviderModelSnapshot,
    ProvidersSnapshotData, Toggle, UpdateModelInput,
};

use client::HttpClients;
use store::Store;

static SHARED_STORE: OnceLock<ProviderStore> = OnceLock::new();

pub(crate) fn shared_store() -> Result<ProviderStore> {
    if let Some(store) = SHARED_STORE.get() {
        return Ok(store.clone());
    }
    let store = ProviderStore::managed()?;
    Ok(SHARED_STORE.get_or_init(|| store).clone())
}

/// Thread-safe handle to custom provider storage and HTTP streaming.
#[derive(Clone)]
pub struct ProviderStore {
    store: Arc<Store>,
    http: Arc<HttpClients>,
}

impl std::fmt::Debug for ProviderStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProviderStore").finish_non_exhaustive()
    }
}

impl ProviderStore {
    /// Opens the managed custom providers store under `~/.cursor-byok-next/providers.json`.
    pub fn managed() -> Result<Self> {
        Ok(Self {
            store: Arc::new(Store::managed()?),
            http: Arc::new(HttpClients::default()),
        })
    }

    /// Opens a custom providers store at an explicit path (for tests).
    #[cfg(test)]
    pub(crate) fn at(path: std::path::PathBuf) -> Result<Self> {
        Ok(Self {
            store: Arc::new(Store::open(path)?),
            http: Arc::new(HttpClients::default()),
        })
    }

    pub(crate) fn snapshot(&self) -> ProvidersSnapshotData {
        self.store.snapshot()
    }

    pub(crate) fn configured_models(&self) -> Vec<CatalogModel> {
        self.store.configured_models()
    }

    pub(crate) fn model(&self, id: &str) -> Option<CatalogModel> {
        self.store.model(id)
    }

    pub(crate) fn stream_model(
        &self,
        invocation: ModelInvocation,
        cancellation: CancellationToken,
        recorder: Option<CallRecorder>,
    ) -> ProviderStream {
        client::stream_model(
            Arc::clone(&self.store),
            Arc::clone(&self.http),
            invocation,
            cancellation,
            recorder,
        )
    }

    pub(crate) fn create_provider(
        &self,
        name: &str,
        base_url: &str,
        protocol: ProtocolKind,
        initial_key_label: Option<&str>,
        initial_key_secret: Option<&str>,
    ) -> Result<(String, ProvidersSnapshotData)> {
        self.store.create_provider(
            name,
            base_url,
            protocol,
            initial_key_label,
            initial_key_secret,
        )
    }

    pub(crate) fn update_provider(
        &self,
        provider_id: &str,
        name: &str,
        base_url: &str,
        protocol: ProtocolKind,
    ) -> Result<ProvidersSnapshotData> {
        self.store
            .update_provider(provider_id, name, base_url, protocol)
    }

    pub(crate) fn set_provider_enabled(
        &self,
        provider_id: &str,
        state: Toggle,
    ) -> Result<ProvidersSnapshotData> {
        self.store.set_provider_enabled(provider_id, state)
    }

    pub(crate) fn delete_provider(&self, provider_id: &str) -> Result<ProvidersSnapshotData> {
        self.store.delete_provider(provider_id)
    }

    pub(crate) fn add_key(
        &self,
        provider_id: &str,
        label: &str,
        secret: &str,
    ) -> Result<ProvidersSnapshotData> {
        self.store.add_key(provider_id, label, secret)
    }

    pub(crate) fn update_key(
        &self,
        provider_id: &str,
        key_id: &str,
        label: &str,
        secret: Option<&str>,
    ) -> Result<ProvidersSnapshotData> {
        self.store.update_key(provider_id, key_id, label, secret)
    }

    pub(crate) fn set_key_enabled(
        &self,
        provider_id: &str,
        key_id: &str,
        state: Toggle,
    ) -> Result<ProvidersSnapshotData> {
        self.store.set_key_enabled(provider_id, key_id, state)
    }

    pub(crate) fn remove_key(
        &self,
        provider_id: &str,
        key_id: &str,
    ) -> Result<ProvidersSnapshotData> {
        self.store.remove_key(provider_id, key_id)
    }

    pub(crate) fn add_models(
        &self,
        provider_id: &str,
        models: Vec<AddModelInput>,
    ) -> Result<ProvidersSnapshotData> {
        self.store.add_models(provider_id, models)
    }

    pub(crate) fn update_model(
        &self,
        provider_id: &str,
        input: &UpdateModelInput,
    ) -> Result<ProvidersSnapshotData> {
        self.store.update_model(provider_id, input)
    }

    pub(crate) fn set_model_enabled(
        &self,
        provider_id: &str,
        model_id: &str,
        state: Toggle,
    ) -> Result<ProvidersSnapshotData> {
        self.store.set_model_enabled(provider_id, model_id, state)
    }

    pub(crate) fn remove_model(
        &self,
        provider_id: &str,
        model_id: &str,
    ) -> Result<ProvidersSnapshotData> {
        self.store.remove_model(provider_id, model_id)
    }

    pub(crate) async fn fetch_models(&self, provider_id: &str) -> Result<Vec<FetchedModel>> {
        let target = self.store.resolve_fetch(provider_id)?;
        let url = Url::parse(&target.base_url)
            .map_err(|error| Error::Config(format!("invalid provider base URL: {error}")))?;
        let client = self.http.client_for(&url)?;
        fetch::fetch_models(&client, &target.base_url, target.protocol, &target.secret).await
    }

    pub(crate) async fn preview_models(
        &self,
        base_url: &str,
        protocol: ProtocolKind,
        secret: &str,
    ) -> Result<Vec<FetchedModel>> {
        let base_url = store::normalize_base_url(base_url)?;
        let url = Url::parse(&base_url)
            .map_err(|error| Error::Config(format!("invalid provider base URL: {error}")))?;
        let client = self.http.client_for(&url)?;
        fetch::fetch_models(&client, &base_url, protocol, secret).await
    }

    pub(crate) async fn detect_protocols(
        &self,
        base_url: &str,
        secret: &str,
        model: &str,
        picked: &[String],
    ) -> Result<Vec<detect::Detection>> {
        let base_url = store::normalize_base_url(base_url)?;
        let url = Url::parse(&base_url)
            .map_err(|error| Error::Config(format!("invalid provider base URL: {error}")))?;
        let client = self.http.client_for(&url)?;
        let mut ask = model.trim().to_owned();
        if ask.is_empty() {
            ask = picked
                .iter()
                .map(|item| item.trim())
                .find(|item| !item.is_empty())
                .unwrap_or("")
                .to_owned();
        }
        if ask.is_empty()
            && let Ok(listed) =
                fetch::fetch_models(&client, &base_url, ProtocolKind::OpenAiChat, secret).await
        {
            ask = listed
                .first()
                .map(|item| item.id.clone())
                .unwrap_or_default();
        }
        Ok(detect::detect_protocols(&client, &base_url, secret, &ask).await)
    }

    pub(crate) async fn detect_models(
        &self,
        base_url: &str,
        secret: &str,
        models: &[String],
    ) -> Result<(Vec<detect::ModelDetection>, Vec<detect::Detection>)> {
        let base_url = store::normalize_base_url(base_url)?;
        let url = Url::parse(&base_url)
            .map_err(|error| Error::Config(format!("invalid provider base URL: {error}")))?;
        let client = self.http.client_for(&url)?;
        Ok(detect::detect_models(&client, &base_url, secret, models).await)
    }
}
