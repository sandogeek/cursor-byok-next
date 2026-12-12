//! Native `Providers` class and `JsObject` views exposed to TSX via `cursor-byok-next/native`.

use nsh_core::prelude::*;

use crate::{Error, Result};

use super::{
    AddModelInput, CustomProviderSnapshot, FetchedModel, LocalMagpieStatusSnapshot, ModelUpdate,
    ProviderImageModelSnapshot, ProviderKeySnapshot, ProviderKind, ProviderModelSnapshot,
    ProviderStore, ProvidersSnapshotData, Toggle,
    adapters::{CallIdPolicy, ProtocolKind},
};

/// Redacted API key summary mirrored to TSX.
#[derive(Debug, Clone, PartialEq, Eq, JsObject)]
pub struct ProviderKeyView {
    pub id: String,
    pub label: String,
    pub masked_secret: String,
    pub enabled: bool,
}

impl From<ProviderKeySnapshot> for ProviderKeyView {
    fn from(value: ProviderKeySnapshot) -> Self {
        Self {
            id: value.id,
            label: value.label,
            masked_secret: value.masked_secret,
            enabled: value.enabled,
        }
    }
}

/// What one million tokens of a model cost, in US dollars.
#[derive(Debug, Clone, PartialEq, JsObject)]
pub struct ModelPriceView {
    pub input: f64,
    pub output: f64,
    pub cache_read: f64,
    pub cache_write: f64,
    pub cache_write_1h: Option<f64>,
    pub tiers: Vec<ModelPriceTierView>,
}

/// The prices that start above a number of input tokens.
#[derive(Debug, Clone, PartialEq, JsObject)]
pub struct ModelPriceTierView {
    pub above: u64,
    pub input: f64,
    pub output: f64,
    pub cache_read: f64,
    pub cache_write: f64,
}

/// One request header configured for a model.
#[derive(Debug, Clone, PartialEq, Eq, JsObject)]
pub struct ModelHeaderView {
    pub name: String,
    pub value: String,
}

impl From<super::ModelPrice> for ModelPriceView {
    fn from(value: super::ModelPrice) -> Self {
        Self {
            input: value.input,
            output: value.output,
            cache_read: value.cache_read,
            cache_write: value.cache_write,
            cache_write_1h: value.cache_write_1h,
            tiers: value.tiers.into_iter().map(Into::into).collect(),
        }
    }
}

impl From<super::ModelPriceTier> for ModelPriceTierView {
    fn from(value: super::ModelPriceTier) -> Self {
        Self {
            above: value.above,
            input: value.input,
            output: value.output,
            cache_read: value.cache_read,
            cache_write: value.cache_write,
        }
    }
}

impl From<super::ModelHeader> for ModelHeaderView {
    fn from(value: super::ModelHeader) -> Self {
        Self {
            name: value.name,
            value: value.value,
        }
    }
}

/// Custom model entry mirrored to TSX.
#[derive(Debug, Clone, PartialEq, JsObject)]
pub struct ProviderModelView {
    pub id: String,
    pub display_name: String,
    pub protocol: Option<ProtocolKind>,
    pub images: bool,
    pub max_output_tokens: Option<u32>,
    pub context_window: Option<u32>,
    pub price: Option<ModelPriceView>,
    pub efforts: Option<Vec<String>>,
    pub fast: bool,
    pub call_id_policy: CallIdPolicy,
    pub system_prompt: Option<String>,
    pub headers: Vec<ModelHeaderView>,
    pub enabled: bool,
}

impl From<ProviderModelSnapshot> for ProviderModelView {
    fn from(value: ProviderModelSnapshot) -> Self {
        Self {
            id: value.id,
            display_name: value.display_name,
            protocol: value.protocol,
            images: value.images,
            max_output_tokens: value
                .max_output_tokens
                .and_then(|tokens| u32::try_from(tokens).ok()),
            context_window: value
                .context_window
                .and_then(|tokens| u32::try_from(tokens).ok()),
            price: value.price.map(Into::into),
            efforts: value.efforts,
            fast: value.fast,
            call_id_policy: value.call_id_policy,
            system_prompt: value.system_prompt,
            headers: value.headers.into_iter().map(Into::into).collect(),
            enabled: value.enabled,
        }
    }
}

/// Image-generation model entry mirrored to TSX for `LocalMagpie`.
#[derive(Debug, Clone, PartialEq, Eq, JsObject)]
pub struct ProviderImageModelView {
    pub id: String,
    pub display_name: String,
}

impl From<ProviderImageModelSnapshot> for ProviderImageModelView {
    fn from(value: ProviderImageModelSnapshot) -> Self {
        Self {
            id: value.id,
            display_name: value.display_name,
        }
    }
}

/// Live sync state for the special `LocalMagpie` provider.
#[derive(Debug, Clone, PartialEq, Eq, JsObject)]
pub struct LocalMagpieStatusView {
    pub config_dir: String,
    pub cache_dir: String,
    pub gateway_url: String,
    pub synced_at_ms: Option<i64>,
    pub error: Option<String>,
    pub image_models: Vec<ProviderImageModelView>,
}

impl From<LocalMagpieStatusSnapshot> for LocalMagpieStatusView {
    fn from(value: LocalMagpieStatusSnapshot) -> Self {
        Self {
            config_dir: value.config_dir,
            cache_dir: value.cache_dir,
            gateway_url: value.gateway_url,
            synced_at_ms: value.synced_at_ms,
            error: value.error,
            image_models: value.image_models.into_iter().map(Into::into).collect(),
        }
    }
}

/// Custom provider summary mirrored to TSX.
#[derive(Debug, Clone, PartialEq, JsObject)]
pub struct CustomProviderView {
    pub id: String,
    pub name: String,
    pub kind: ProviderKind,
    pub base_url: String,
    pub host: String,
    pub protocol: ProtocolKind,
    pub enabled: bool,
    pub keys: Vec<ProviderKeyView>,
    pub models: Vec<ProviderModelView>,
    pub local_magpie: Option<LocalMagpieStatusView>,
}

impl From<CustomProviderSnapshot> for CustomProviderView {
    fn from(value: CustomProviderSnapshot) -> Self {
        Self {
            id: value.id,
            name: value.name,
            kind: value.kind,
            base_url: value.base_url,
            host: value.host,
            protocol: value.protocol,
            enabled: value.enabled,
            keys: value.keys.into_iter().map(Into::into).collect(),
            models: value.models.into_iter().map(Into::into).collect(),
            local_magpie: value.local_magpie.map(Into::into),
        }
    }
}

/// Full redacted list of custom providers.
#[derive(Debug, Clone, PartialEq, JsObject)]
pub struct ProvidersSnapshot {
    pub providers: Vec<CustomProviderView>,
}

impl From<ProvidersSnapshotData> for ProvidersSnapshot {
    fn from(value: ProvidersSnapshotData) -> Self {
        Self {
            providers: value.providers.into_iter().map(Into::into).collect(),
        }
    }
}

/// Result returned when creating a custom provider.
#[derive(Debug, Clone, PartialEq, JsObject)]
pub struct ProviderCreateResult {
    pub provider_id: String,
    pub snapshot: ProvidersSnapshot,
}

/// One model discovered from `/models`, with the capabilities the response
/// advertised so the add form can pre-fill the model rather than default it.
#[derive(Debug, Clone, PartialEq, JsObject)]
pub struct FetchedModelView {
    pub id: String,
    pub display_name: String,
    pub context_window: Option<u32>,
    pub max_output_tokens: Option<u32>,
    pub images: bool,
    pub efforts: Option<Vec<String>>,
    pub fast: bool,
    pub price: Option<ModelPriceView>,
    pub protocol: Option<ProtocolKind>,
}

impl From<FetchedModel> for FetchedModelView {
    fn from(value: FetchedModel) -> Self {
        Self {
            id: value.id,
            display_name: value.display_name,
            context_window: value
                .context_window
                .and_then(|tokens| u32::try_from(tokens).ok()),
            max_output_tokens: value
                .max_output_tokens
                .and_then(|tokens| u32::try_from(tokens).ok()),
            images: value.images,
            efforts: value.efforts,
            fast: value.fast,
            price: value.price.map(Into::into),
            protocol: value.protocol,
        }
    }
}

/// One protocol probe from Detect APIs.
#[derive(Debug, Clone, PartialEq, Eq, JsObject)]
pub struct DetectionView {
    pub protocol: ProtocolKind,
    pub ok: bool,
    pub status: Option<u32>,
    pub error: String,
    pub ms: u32,
    pub base: String,
    pub model: String,
}

impl From<super::detect::Detection> for DetectionView {
    fn from(value: super::detect::Detection) -> Self {
        Self {
            protocol: value.protocol,
            ok: value.ok,
            status: value.status,
            error: value.error,
            ms: value.ms,
            base: value.base,
            model: value.model,
        }
    }
}

/// Per-model protocol probes from "each picked model".
#[derive(Debug, Clone, PartialEq, Eq, JsObject)]
pub struct ModelDetectionView {
    pub model: String,
    pub results: Vec<DetectionView>,
}

impl From<super::detect::ModelDetection> for ModelDetectionView {
    fn from(value: super::detect::ModelDetection) -> Self {
        Self {
            model: value.model,
            results: value.results.into_iter().map(Into::into).collect(),
        }
    }
}

/// Combined per-model grid and the summary Detect APIs would show.
#[derive(Debug, Clone, PartialEq, Eq, JsObject)]
pub struct DetectModelsView {
    pub models: Vec<ModelDetectionView>,
    pub results: Vec<DetectionView>,
}

/// Standalone custom model providers store and `/models` fetcher.
#[class]
pub struct Providers {
    store: ProviderStore,
}

impl std::fmt::Debug for Providers {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Providers")
            .field("store", &self.store)
            .finish()
    }
}

async fn run_store<T, F>(store: ProviderStore, op: F) -> Result<T>
where
    T: Send + 'static,
    F: FnOnce(&ProviderStore) -> Result<T> + Send + 'static,
{
    blocking(move || op(&store))
        .await
        .map_err(|error| Error::Runtime(format!("custom provider task failed: {error}")))?
}

#[class]
impl Providers {
    /// Opens the shared process-wide custom providers store.
    pub fn new() -> Result<Self, Error> {
        Ok(Self {
            store: super::shared_store()?,
        })
    }

    /// Reads the current redacted list of custom providers.
    #[expect(
        clippy::unused_async,
        clippy::unused_async_trait_impl,
        reason = "the #[class] binding is async-only; a sync member would change the generated TSX type"
    )]
    pub async fn snapshot(this: Instance<Self>) -> ProvidersSnapshot {
        this.with(|providers| providers.store.snapshot().into())
    }

    /// Creates a new custom provider and an optional initial API key.
    pub async fn create_provider(
        this: Instance<Self>,
        name: String,
        base_url: String,
        protocol: ProtocolKind,
        initial_key_label: Option<String>,
        initial_key_secret: Option<String>,
    ) -> Result<ProviderCreateResult, Error> {
        let store = this.with(|providers| providers.store.clone());
        let (provider_id, snapshot) = run_store(store, move |store| {
            store.create_provider(
                &name,
                &base_url,
                protocol,
                initial_key_label.as_deref(),
                initial_key_secret.as_deref(),
            )
        })
        .await?;
        Ok(ProviderCreateResult {
            provider_id,
            snapshot: snapshot.into(),
        })
    }

    /// Updates Local Magpie's display name or optional Magpie directory overrides.
    pub async fn update_local_magpie(
        this: Instance<Self>,
        provider_id: String,
        name: String,
        config_dir: Option<String>,
        cache_dir: Option<String>,
    ) -> Result<ProvidersSnapshot, Error> {
        let store = this.with(|providers| providers.store.clone());
        store
            .update_local_magpie(
                &provider_id,
                &name,
                config_dir.as_deref(),
                cache_dir.as_deref(),
            )
            .await
            .map(Into::into)
    }

    /// Triggers an immediate rescan of Local Magpie's files (with gateway fallback).
    pub async fn sync_local_magpie(this: Instance<Self>) -> Result<ProvidersSnapshot, Error> {
        let store = this.with(|providers| providers.store.clone());
        store.sync_local_magpie().await.map(Into::into)
    }

    /// Updates a custom provider's name, base URL, and default protocol.
    pub async fn update_provider(
        this: Instance<Self>,
        provider_id: String,
        name: String,
        base_url: String,
        protocol: ProtocolKind,
    ) -> Result<ProvidersSnapshot, Error> {
        let store = this.with(|providers| providers.store.clone());
        run_store(store, move |store| {
            store.update_provider(&provider_id, &name, &base_url, protocol)
        })
        .await
        .map(Into::into)
    }

    /// Enables or disables a custom provider.
    #[expect(
        clippy::fn_params_excessive_bools,
        reason = "the native boundary takes the switch's boolean directly"
    )]
    pub async fn set_provider_enabled(
        this: Instance<Self>,
        provider_id: String,
        enabled: bool,
    ) -> Result<ProvidersSnapshot, Error> {
        let store = this.with(|providers| providers.store.clone());
        store
            .set_provider_enabled(&provider_id, Toggle::from(enabled))
            .await
            .map(Into::into)
    }

    /// Permanently removes a custom provider and all of its keys and models.
    pub async fn delete_provider(
        this: Instance<Self>,
        provider_id: String,
    ) -> Result<ProvidersSnapshot, Error> {
        let store = this.with(|providers| providers.store.clone());
        run_store(store, move |store| store.delete_provider(&provider_id))
            .await
            .map(Into::into)
    }

    /// Adds a new API key to a custom provider.
    pub async fn add_key(
        this: Instance<Self>,
        provider_id: String,
        label: String,
        secret: String,
    ) -> Result<ProvidersSnapshot, Error> {
        let store = this.with(|providers| providers.store.clone());
        run_store(store, move |store| {
            store.add_key(&provider_id, &label, &secret)
        })
        .await
        .map(Into::into)
    }

    /// Updates an API key's label and optionally rotates its secret.
    pub async fn update_key(
        this: Instance<Self>,
        provider_id: String,
        key_id: String,
        label: String,
        secret: Option<String>,
    ) -> Result<ProvidersSnapshot, Error> {
        let store = this.with(|providers| providers.store.clone());
        run_store(store, move |store| {
            store.update_key(&provider_id, &key_id, &label, secret.as_deref())
        })
        .await
        .map(Into::into)
    }

    /// Enables or disables a single API key in round-robin rotation.
    #[expect(
        clippy::fn_params_excessive_bools,
        reason = "the native boundary takes the switch's boolean directly"
    )]
    pub async fn set_key_enabled(
        this: Instance<Self>,
        provider_id: String,
        key_id: String,
        enabled: bool,
    ) -> Result<ProvidersSnapshot, Error> {
        let store = this.with(|providers| providers.store.clone());
        run_store(store, move |store| {
            store.set_key_enabled(&provider_id, &key_id, Toggle::from(enabled))
        })
        .await
        .map(Into::into)
    }

    /// Removes an API key from a custom provider.
    pub async fn remove_key(
        this: Instance<Self>,
        provider_id: String,
        key_id: String,
    ) -> Result<ProvidersSnapshot, Error> {
        let store = this.with(|providers| providers.store.clone());
        run_store(store, move |store| store.remove_key(&provider_id, &key_id))
            .await
            .map(Into::into)
    }

    /// Adds one or more models (JSON array of `AddModelInput`) to a custom provider.
    pub async fn add_models(
        this: Instance<Self>,
        provider_id: String,
        models_json: String,
    ) -> Result<ProvidersSnapshot, Error> {
        let models: Vec<AddModelInput> = serde_json::from_str(&models_json)?;
        let store = this.with(|providers| providers.store.clone());
        run_store(store, move |store| store.add_models(&provider_id, models))
            .await
            .map(Into::into)
    }

    /// Applies the editor's model drafts in one atomic write.
    pub async fn update_models(
        this: Instance<Self>,
        provider_id: String,
        updates_json: String,
    ) -> Result<ProvidersSnapshot, Error> {
        let updates: Vec<ModelUpdate> = serde_json::from_str(&updates_json)?;
        let store = this.with(|providers| providers.store.clone());
        run_store(store, move |store| {
            store.update_models(&provider_id, updates)
        })
        .await
        .map(Into::into)
    }

    /// Asks one configured model on its own protocol, as its menu's test does.
    pub async fn test_model(
        this: Instance<Self>,
        provider_id: String,
        model_id: String,
    ) -> Result<DetectionView, Error> {
        let store = this.with(|providers| providers.store.clone());
        Ok(store.test_model(&provider_id, &model_id).await?.into())
    }

    /// Enables or disables a model in a custom provider.
    #[expect(
        clippy::fn_params_excessive_bools,
        reason = "the native boundary takes the switch's boolean directly"
    )]
    pub async fn set_model_enabled(
        this: Instance<Self>,
        provider_id: String,
        model_id: String,
        enabled: bool,
    ) -> Result<ProvidersSnapshot, Error> {
        let store = this.with(|providers| providers.store.clone());
        run_store(store, move |store| {
            store.set_model_enabled(&provider_id, &model_id, Toggle::from(enabled))
        })
        .await
        .map(Into::into)
    }

    /// Switches every listed model on or off in one atomic write, as a
    /// group heading's toggle does.
    #[expect(
        clippy::fn_params_excessive_bools,
        reason = "the native boundary takes the switch's boolean directly"
    )]
    pub async fn set_models_enabled(
        this: Instance<Self>,
        provider_id: String,
        model_ids_json: String,
        enabled: bool,
    ) -> Result<ProvidersSnapshot, Error> {
        let model_ids: Vec<String> = serde_json::from_str(&model_ids_json)?;
        let store = this.with(|providers| providers.store.clone());
        run_store(store, move |store| {
            store.set_models_enabled(&provider_id, &model_ids, Toggle::from(enabled))
        })
        .await
        .map(Into::into)
    }

    /// Removes a model from a custom provider.
    pub async fn remove_model(
        this: Instance<Self>,
        provider_id: String,
        model_id: String,
    ) -> Result<ProvidersSnapshot, Error> {
        let store = this.with(|providers| providers.store.clone());
        run_store(store, move |store| {
            store.remove_model(&provider_id, &model_id)
        })
        .await
        .map(Into::into)
    }

    /// Fetches `/models` from the provider's endpoint using an enabled key,
    /// optionally overriding the saved base URL and protocol with unsaved form values.
    pub async fn fetch_models(
        this: Instance<Self>,
        provider_id: String,
        base_url: Option<String>,
        protocol: Option<ProtocolKind>,
    ) -> Result<Vec<FetchedModelView>, Error> {
        let store = this.with(|providers| providers.store.clone());
        let fetched = store
            .fetch_models(&provider_id, base_url.as_deref(), protocol)
            .await?;
        Ok(fetched.into_iter().map(Into::into).collect())
    }

    /// Fetches `/models` from a URL and key that have not been saved yet.
    pub async fn preview_models(
        this: Instance<Self>,
        base_url: String,
        protocol: ProtocolKind,
        api_key: String,
    ) -> Result<Vec<FetchedModelView>, Error> {
        let store = this.with(|providers| providers.store.clone());
        let fetched = store.preview_models(&base_url, protocol, &api_key).await?;
        Ok(fetched.into_iter().map(Into::into).collect())
    }

    /// Asks one model that the add form has not saved yet.
    pub async fn test_preview_model(
        this: Instance<Self>,
        base_url: String,
        api_key: String,
        protocol: ProtocolKind,
        model: String,
    ) -> Result<DetectionView, Error> {
        let store = this.with(|providers| providers.store.clone());
        Ok(store
            .test_preview_model(&base_url, &api_key, protocol, &model)
            .await?
            .into())
    }

    /// Sends the smallest request to each protocol at the typed Base URL.
    pub async fn detect_protocols(
        this: Instance<Self>,
        base_url: String,
        api_key: String,
        model: String,
        picked_json: String,
    ) -> Result<Vec<DetectionView>, Error> {
        let picked: Vec<String> = if picked_json.trim().is_empty() {
            Vec::new()
        } else {
            serde_json::from_str(&picked_json)?
        };
        let store = this.with(|providers| providers.store.clone());
        let detections = store
            .detect_protocols(&base_url, &api_key, &model, &picked)
            .await?;
        Ok(detections.into_iter().map(Into::into).collect())
    }

    /// Asks each typed model on every protocol, a few at a time.
    pub async fn detect_models(
        this: Instance<Self>,
        base_url: String,
        api_key: String,
        models_json: String,
    ) -> Result<DetectModelsView, Error> {
        let models: Vec<String> = if models_json.trim().is_empty() {
            Vec::new()
        } else {
            serde_json::from_str(&models_json)?
        };
        let store = this.with(|providers| providers.store.clone());
        let (per_model, results) = store.detect_models(&base_url, &api_key, &models).await?;
        Ok(DetectModelsView {
            models: per_model.into_iter().map(Into::into).collect(),
            results: results.into_iter().map(Into::into).collect(),
        })
    }
}
