//! Standalone custom model providers: configuration, multi-key rotation, `/models` discovery, and inference.

pub(crate) mod adapters;
mod bridge;
mod client;
mod detect;
mod fetch;
mod local_magpie;
mod snapshots;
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

pub(crate) use adapters::system_one::{
    DecisionAnswer, DecisionQuestion, DecisionRequest, DecisionResponse,
};
pub use adapters::{CallIdPolicy, ProtocolKind};
pub use bridge::{
    CustomProviderView, DetectModelsView, DetectionView, FetchedModelView, LocalMagpieStatusView,
    ModelDetectionView, ProviderCreateResult, ProviderImageModelView, ProviderKeyView,
    ProviderModelView, Providers, ProvidersSnapshot,
};
pub(crate) use fetch::FetchedModel;
pub use snapshots::ProviderKind;
pub(crate) use snapshots::{
    AddModelInput, CustomProviderSnapshot, LocalMagpieStatusSnapshot, ModelHeader, ModelPrice,
    ModelPriceTier, ModelUpdate, ProviderImageModelSnapshot, ProviderKeySnapshot,
    ProviderModelSnapshot, ProvidersSnapshotData,
};
pub(crate) use store::{
    CustomProviderRecord, ProviderImportMode, ProviderImportStats, ProvidersRollbackSnapshot,
    ResolvedProviderEndpoint, SecretPolicy, Toggle, summarize_backup_providers,
};

use client::HttpClients;
use local_magpie::LocalMagpie;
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
    local_magpie: Arc<LocalMagpie>,
}

impl std::fmt::Debug for ProviderStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProviderStore").finish_non_exhaustive()
    }
}

impl ProviderStore {
    fn build(store: Store) -> Self {
        let http = Arc::new(HttpClients::default());
        let local_magpie = Arc::new(LocalMagpie::new(Arc::clone(&http)));
        if let Some(config) = store.local_magpie_config() {
            if store
                .local_magpie_meta()
                .is_some_and(|(_, enabled)| enabled)
            {
                local_magpie.configure(config);
            } else {
                local_magpie.remember(config);
            }
        }
        Self {
            store: Arc::new(store),
            http,
            local_magpie,
        }
    }

    /// Opens the managed custom providers store under `~/.cursor-byok-next/providers.json`.
    pub fn managed() -> Result<Self> {
        Ok(Self::build(Store::managed()?))
    }

    /// Opens a custom providers store at an explicit path (for tests).
    #[cfg(test)]
    pub(crate) fn at(path: std::path::PathBuf) -> Result<Self> {
        Ok(Self::build(Store::open(path)?))
    }

    /// Opens the built-in Local Magpie provider with isolated test directories.
    #[cfg(test)]
    pub(crate) fn at_with_local_magpie(
        path: std::path::PathBuf,
        config_dir: &str,
        cache_dir: &str,
    ) -> Result<Self> {
        let store = Store::open(path)?.with_local_magpie();
        store.update_local_magpie(
            store::LOCAL_MAGPIE_PROVIDER_ID,
            store::LOCAL_MAGPIE_DEFAULT_NAME,
            Some(config_dir),
            Some(cache_dir),
        )?;
        Ok(Self::build(store))
    }

    #[cfg(test)]
    pub(crate) fn local_magpie_watching(&self) -> bool {
        self.local_magpie.is_watching()
    }

    pub(crate) fn snapshot(&self) -> ProvidersSnapshotData {
        let mut snapshot = self.store.snapshot();
        for provider in &mut snapshot.providers {
            if provider.kind == ProviderKind::LocalMagpie {
                let (gateway_url, models, status) = self.local_magpie.snapshot_overlay();
                provider.base_url.clone_from(&gateway_url);
                provider.host = store::host_label(&gateway_url);
                provider.models = models;
                provider.local_magpie = Some(status);
            }
        }
        snapshot
    }

    pub(crate) fn configured_models(&self) -> Vec<CatalogModel> {
        let mut models = self.store.configured_models();
        if let Some((name, true)) = self.store.local_magpie_meta() {
            let (gateway_url, magpie_models) = self.local_magpie.models();
            models.extend(
                magpie_models
                    .iter()
                    .filter(|model| !model.protocol.is_some_and(ProtocolKind::is_decision))
                    .map(|model| {
                        store::catalog_model_from_snapshot(
                            store::LOCAL_MAGPIE_PROVIDER_ID,
                            &name,
                            &gateway_url,
                            model,
                        )
                    }),
            );
        }
        models
    }

    pub(crate) fn model(&self, id: &str) -> Option<CatalogModel> {
        if let Some(found) = self.store.model(id) {
            return Some(found);
        }
        let (catalog, protocol) = self.local_magpie_auto_review_model(id)?;
        (!protocol.is_decision()).then_some(catalog)
    }

    pub(crate) fn auto_review_model(&self, id: &str) -> Option<(CatalogModel, ProtocolKind)> {
        if let Some(found) = self.store.auto_review_model(id) {
            return Some(found);
        }
        self.local_magpie_auto_review_model(id)
    }

    fn local_magpie_auto_review_model(&self, id: &str) -> Option<(CatalogModel, ProtocolKind)> {
        let (provider_id, upstream_id) = store::parse_custom_model_id_parts(id)?;
        if provider_id != store::LOCAL_MAGPIE_PROVIDER_ID {
            return None;
        }
        let (name, true) = self.store.local_magpie_meta()? else {
            return None;
        };
        let (gateway_url, model) = self.local_magpie.model_snapshot(upstream_id)?;
        let protocol = model.protocol.unwrap_or(ProtocolKind::OpenAiChat);
        Some((
            store::catalog_model_from_snapshot(
                store::LOCAL_MAGPIE_PROVIDER_ID,
                &name,
                &gateway_url,
                &model,
            ),
            protocol,
        ))
    }

    /// What a recorded call's model charges, when the model has a price.
    pub(crate) fn price(&self, model_hash: &str) -> Option<ModelPrice> {
        if let Some(price) = self.store.price(model_hash) {
            return Some(price);
        }
        let (provider_id, upstream_id) = store::parse_custom_model_id_parts(model_hash)?;
        if provider_id != store::LOCAL_MAGPIE_PROVIDER_ID {
            return None;
        }
        self.local_magpie.price(upstream_id)
    }

    fn resolve_call(&self, custom_id: &str) -> Result<store::ResolvedCallTarget> {
        if let Some((provider_id, upstream_id)) = store::parse_custom_model_id_parts(custom_id)
            && provider_id == store::LOCAL_MAGPIE_PROVIDER_ID
        {
            let Some((name, enabled)) = self.store.local_magpie_meta() else {
                return Err(Error::NotFound(format!(
                    "custom provider '{}' not found",
                    store::LOCAL_MAGPIE_PROVIDER_ID
                )));
            };
            return self
                .local_magpie
                .resolve_call(&name, Toggle::from(enabled), upstream_id);
        }
        self.store.resolve_call(custom_id)
    }

    pub(crate) fn resolve_provider_endpoint(
        &self,
        provider_id: &str,
    ) -> Result<ResolvedProviderEndpoint> {
        if provider_id == store::LOCAL_MAGPIE_PROVIDER_ID {
            let Some((name, enabled)) = self.store.local_magpie_meta() else {
                return Err(Error::NotFound(format!(
                    "custom provider '{}' not found",
                    store::LOCAL_MAGPIE_PROVIDER_ID
                )));
            };
            return self
                .local_magpie
                .resolve_provider_endpoint(&name, Toggle::from(enabled));
        }
        self.store.resolve_provider_endpoint(provider_id)
    }

    pub(crate) fn http_client_for(&self, url: &Url) -> Result<reqwest::Client> {
        self.http.client_for(url)
    }

    pub(crate) fn stream_model(
        &self,
        invocation: ModelInvocation,
        cancellation: CancellationToken,
        recorder: Option<CallRecorder>,
    ) -> ProviderStream {
        let target = self.resolve_call(&invocation.request.model.model_id);
        client::stream_target(
            Arc::clone(&self.http),
            target,
            invocation,
            cancellation,
            recorder,
        )
    }

    pub(crate) async fn decide_model(
        &self,
        model_id: &str,
        request: DecisionRequest,
        cancellation: CancellationToken,
        recorder: Option<CallRecorder>,
    ) -> Result<DecisionResponse> {
        let target = self.resolve_call(model_id);
        client::decide_target(
            Arc::clone(&self.http),
            target,
            request,
            cancellation,
            recorder,
        )
        .await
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

    pub(crate) async fn update_local_magpie(
        &self,
        provider_id: &str,
        name: &str,
        config_dir: Option<&str>,
        cache_dir: Option<&str>,
    ) -> Result<ProvidersSnapshotData> {
        self.store
            .update_local_magpie(provider_id, name, config_dir, cache_dir)?;
        self.apply_local_magpie_runtime().await;
        Ok(self.snapshot())
    }

    pub(crate) async fn sync_local_magpie(&self) -> Result<ProvidersSnapshotData> {
        if let Some(config) = self.store.local_magpie_config() {
            if !self.local_magpie_enabled() {
                self.local_magpie.remember(config);
            }
            self.local_magpie.reload_now().await;
        }
        Ok(self.snapshot())
    }

    pub(crate) async fn set_provider_enabled(
        &self,
        provider_id: &str,
        state: Toggle,
    ) -> Result<ProvidersSnapshotData> {
        self.store.set_provider_enabled(provider_id, state)?;
        if provider_id == store::LOCAL_MAGPIE_PROVIDER_ID {
            self.apply_local_magpie_runtime().await;
        }
        Ok(self.snapshot())
    }

    pub(crate) fn export_backup(&self, secrets: SecretPolicy) -> Vec<CustomProviderRecord> {
        self.store.export_records(secrets)
    }

    pub(crate) fn validate_backup(
        records: &[CustomProviderRecord],
        secrets: SecretPolicy,
    ) -> Result<()> {
        Store::validate_import(records, secrets)
    }

    pub(crate) fn import_backup_sync(
        &self,
        incoming: &[CustomProviderRecord],
        mode: ProviderImportMode,
        secrets: SecretPolicy,
    ) -> Result<(ProviderImportStats, ProvidersRollbackSnapshot)> {
        self.store.import_records(incoming, mode, secrets)
    }

    pub(crate) fn restore_backup_rollback_sync(
        &self,
        snapshot: ProvidersRollbackSnapshot,
    ) -> Result<()> {
        self.store.restore_rollback(snapshot)
    }

    pub(crate) async fn refresh_local_magpie_runtime(&self) {
        self.apply_local_magpie_runtime().await;
    }

    fn local_magpie_enabled(&self) -> bool {
        self.store
            .local_magpie_meta()
            .is_some_and(|(_, enabled)| enabled)
    }

    async fn apply_local_magpie_runtime(&self) {
        let Some(config) = self.store.local_magpie_config() else {
            return;
        };
        if self.local_magpie_enabled() {
            self.local_magpie.configure(config);
            self.local_magpie.reload_now().await;
        } else {
            self.local_magpie.remember(config);
            self.local_magpie.stop_watch();
        }
    }

    pub(crate) fn delete_provider(&self, provider_id: &str) -> Result<ProvidersSnapshotData> {
        self.store.delete_provider(provider_id)?;
        Ok(self.snapshot())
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

    pub(crate) async fn fetch_models(
        &self,
        provider_id: &str,
        base_url_override: Option<&str>,
        protocol_override: Option<ProtocolKind>,
    ) -> Result<Vec<FetchedModel>> {
        let target = self.store.resolve_fetch(provider_id)?;
        let base_url = match base_url_override {
            Some(raw) => store::normalize_base_url(raw)?,
            None => target.base_url,
        };
        let protocol = protocol_override.unwrap_or(target.protocol);
        let url = Url::parse(&base_url)
            .map_err(|error| Error::Config(format!("invalid provider base URL: {error}")))?;
        let client = self.http.client_for(&url)?;
        fetch::fetch_models(&client, &base_url, protocol, &target.secret).await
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
        let target = if provider_id == store::LOCAL_MAGPIE_PROVIDER_ID {
            if self.store.local_magpie_meta().is_none() {
                return Err(Error::NotFound(format!(
                    "custom provider '{provider_id}' not found"
                )));
            }
            self.local_magpie.resolve_test(model_id)?
        } else {
            self.store.resolve_test(provider_id, model_id)?
        };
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

#[cfg(test)]
mod tests {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    use super::*;

    #[tokio::test]
    async fn fetch_models_uses_unsaved_url_and_protocol_overrides() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut buf = [0_u8; 4096];
            let read = socket.read(&mut buf).await.unwrap();
            let req = String::from_utf8_lossy(&buf[..read]).into_owned();
            let body = r#"{"data":[{"id":"claude-override","display_name":"Claude Override"}]}"#;
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            socket.write_all(resp.as_bytes()).await.unwrap();
            req
        });

        let dir = tempfile::tempdir().unwrap();
        let store = ProviderStore::at(dir.path().join("providers.json")).unwrap();
        let (provider_id, _) = store
            .create_provider(
                "Saved Provider",
                "http://127.0.0.1:1/v1",
                ProtocolKind::OpenAiChat,
                Some("default"),
                Some("sk-saved-secret"),
            )
            .unwrap();

        let override_url = format!("http://{addr}/custom");
        let models = store
            .fetch_models(
                &provider_id,
                Some(&override_url),
                Some(ProtocolKind::Anthropic),
            )
            .await
            .unwrap();
        assert_eq!(models.len(), 1);
        assert_eq!(models[0].id, "claude-override");

        let req = server.await.unwrap();
        let lower = req.to_ascii_lowercase();
        assert!(req.starts_with("GET /custom/models "), "req={req}");
        assert!(lower.contains("x-api-key: sk-saved-secret"), "req={req}");

        // Empty override must fail validation instead of silently falling back to the saved URL.
        let empty_err = store
            .fetch_models(&provider_id, Some("   "), None)
            .await
            .unwrap_err();
        assert!(matches!(empty_err, Error::Config(_)));
    }
}
