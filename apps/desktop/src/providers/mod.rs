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
    AddModelInput, CustomProviderSnapshot, ModelHeader, ModelPrice, ModelPriceTier, ModelUpdate,
    ProviderKeySnapshot, ProviderModelSnapshot, ProvidersSnapshotData, Toggle,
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

    /// What a recorded call's model charges, when the model has a price.
    pub(crate) fn price(&self, model_hash: &str) -> Option<ModelPrice> {
        self.store.price(model_hash)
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

    pub(crate) fn update_models(
        &self,
        provider_id: &str,
        updates: Vec<ModelUpdate>,
    ) -> Result<ProvidersSnapshotData> {
        self.store.update_models(provider_id, updates)
    }

    pub(crate) fn set_model_enabled(
        &self,
        provider_id: &str,
        model_id: &str,
        state: Toggle,
    ) -> Result<ProvidersSnapshotData> {
        self.store.set_model_enabled(provider_id, model_id, state)
    }

    /// Switches a group of models on or off in one atomic write.
    pub(crate) fn set_models_enabled(
        &self,
        provider_id: &str,
        model_ids: &[String],
        state: Toggle,
    ) -> Result<ProvidersSnapshotData> {
        self.store.set_models_enabled(provider_id, model_ids, state)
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

    /// Asks one model on its own protocol, the way the model row's test does.
    pub(crate) async fn test_model(
        &self,
        provider_id: &str,
        model_id: &str,
    ) -> Result<detect::Detection> {
        let target = self.store.resolve_test(provider_id, model_id)?;
        let url = Url::parse(&target.base_url)
            .map_err(|error| Error::Config(format!("invalid provider base URL: {error}")))?;
        let client = self.http.probe_client_for(&url)?;
        Ok(detect::test_model(
            &client,
            &target.base_url,
            &target.secret,
            target.protocol,
            &target.upstream_model_id,
        )
        .await)
    }

    /// Asks one model that the add form has not saved yet, on the protocol
    /// the form picked.
    pub(crate) async fn test_preview_model(
        &self,
        base_url: &str,
        secret: &str,
        protocol: ProtocolKind,
        model: &str,
    ) -> Result<detect::Detection> {
        let base_url = store::normalize_base_url(base_url)?;
        let url = Url::parse(&base_url)
            .map_err(|error| Error::Config(format!("invalid provider base URL: {error}")))?;
        let client = self.http.probe_client_for(&url)?;
        Ok(detect::test_model(&client, &base_url, secret, protocol, model).await)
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
        let client = self.http.probe_client_for(&url)?;
        let mut candidates: Vec<String> = Vec::new();
        for candidate in std::iter::once(model).chain(picked.iter().map(String::as_str)) {
            let id = candidate.trim();
            if !id.is_empty() && !candidates.iter().any(|existing| existing == id) {
                candidates.push(id.to_owned());
            }
        }
        // Nothing typed and nothing picked: the vendor's list is asked, under
        // a bound of its own so it can't hold the probes up.
        if candidates.is_empty()
            && let Ok(listed) =
                fetch::probe_models(&client, &base_url, ProtocolKind::OpenAiChat, secret).await
        {
            candidates.extend(listed.into_iter().map(|item| item.id));
        }
        Ok(detect::detect_protocols(&client, &base_url, secret, &candidates).await)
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
        let client = self.http.probe_client_for(&url)?;
        Ok(detect::detect_models(&client, &base_url, secret, models).await)
    }
}
