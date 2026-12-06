//! Persistence, validation, masking, and round-robin key selection for custom providers.

use std::{
    collections::HashMap,
    fmt, fs,
    path::{Path, PathBuf},
};

use parking_lot::{Mutex, RwLock};
use serde::{Deserialize, Serialize};
use url::Url;

use crate::{
    Error, Result,
    model::{CUSTOM_MODEL_ID_PREFIX, CatalogModel},
};

use super::adapters::ProtocolKind;

pub(crate) fn custom_model_id(provider_id: &str, upstream_model: &str) -> String {
    format!("{CUSTOM_MODEL_ID_PREFIX}{provider_id}/{upstream_model}")
}

struct CustomModelId<'a> {
    provider: &'a str,
    model: &'a str,
}

pub(super) fn parse_custom_model_id_parts(value: &str) -> Option<(&str, &str)> {
    let rest = value.strip_prefix(CUSTOM_MODEL_ID_PREFIX)?;
    let (provider, model) = rest.split_once('/')?;
    (!provider.is_empty() && !model.is_empty()).then_some((provider, model))
}

fn parse_custom_model_id(value: &str) -> Option<CustomModelId<'_>> {
    let (provider, model) = parse_custom_model_id_parts(value)?;
    Some(CustomModelId { provider, model })
}

pub(super) const LOCAL_MAGPIE_PROVIDER_ID: &str = "local-magpie";
pub(super) const LOCAL_MAGPIE_DEFAULT_NAME: &str = "Local Magpie";
pub(super) const LOCAL_MAGPIE_DEFAULT_URL: &str = "http://127.0.0.1:3425";

/// How a provider obtains its configuration and model catalog.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, nsh_core::element::PropEnum,
)]
pub enum ProviderKind {
    #[default]
    #[prop(rename = "custom")]
    #[serde(rename = "custom")]
    Custom,
    #[prop(rename = "local-magpie")]
    #[serde(rename = "local-magpie")]
    LocalMagpie,
}

/// Live sync metadata for the special `LocalMagpie` provider.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LocalMagpieStatusSnapshot {
    pub config_dir: String,
    pub cache_dir: String,
    pub gateway_url: String,
    pub synced_at_ms: Option<i64>,
    pub error: Option<String>,
}

/// Optional directory overrides persisted for `LocalMagpie`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LocalMagpieConfig {
    pub config_dir: Option<String>,
    pub cache_dir: Option<String>,
}

const STORE_VERSION: u32 = 1;
const STORE_FILENAME: &str = "providers.json";
const MAX_STORED_FILE_BYTES: u64 = 16 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Toggle {
    Disabled,
    Enabled,
}

impl From<bool> for Toggle {
    fn from(value: bool) -> Self {
        if value { Self::Enabled } else { Self::Disabled }
    }
}

impl Toggle {
    #[must_use]
    pub const fn is_enabled(self) -> bool {
        matches!(self, Self::Enabled)
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ProvidersFile {
    #[serde(default = "default_version")]
    version: u32,
    #[serde(default)]
    providers: Vec<CustomProviderRecord>,
}

const fn default_version() -> u32 {
    STORE_VERSION
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CustomProviderRecord {
    id: String,
    name: String,
    #[serde(default)]
    kind: ProviderKind,
    base_url: String,
    #[serde(default)]
    protocol: ProtocolKind,
    #[serde(default = "default_true")]
    enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    magpie_config_dir: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    magpie_cache_dir: Option<String>,
    #[serde(default)]
    keys: Vec<ProviderKeyRecord>,
    #[serde(default)]
    models: Vec<CustomModelRecord>,
    #[serde(default)]
    created_at_ms: i64,
    #[serde(default)]
    updated_at_ms: i64,
}

const fn default_true() -> bool {
    true
}

/// What one million tokens of a model cost, in US dollars.
///
/// A model with no price carries `None`: the call log then shows no estimate
/// instead of a made-up one. Tiers are the long-context prices: the highest
/// `above` at or below a call's input tokens wins over the base price.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelPrice {
    pub input: f64,
    pub output: f64,
    #[serde(default)]
    pub cache_read: f64,
    #[serde(default)]
    pub cache_write: f64,
    #[serde(default)]
    pub cache_write_1h: Option<f64>,
    #[serde(default)]
    pub tiers: Vec<ModelPriceTier>,
}

/// The prices that start above a number of input tokens.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelPriceTier {
    pub above: u64,
    pub input: f64,
    pub output: f64,
    #[serde(default)]
    pub cache_read: f64,
    #[serde(default)]
    pub cache_write: f64,
}

impl ModelPrice {
    /// What a call with these token counts costs, in US dollars.
    ///
    /// The long-context tier whose `above` the prompt reached replaces the
    /// base rates for every kind of token in the call.
    #[must_use]
    #[expect(
        clippy::cast_precision_loss,
        clippy::as_conversions,
        reason = "token counts are far below 2^53 in practice, and an estimate does not need exact f64 representation"
    )]
    pub fn cost_usd(
        &self,
        input_tokens: u64,
        output_tokens: u64,
        cache_read_tokens: u64,
        cache_write_tokens: u64,
    ) -> f64 {
        let tier = self
            .tiers
            .iter()
            .filter(|tier| tier.above <= input_tokens)
            .max_by_key(|tier| tier.above);
        let (input, output, cache_read, cache_write) = tier.map_or(
            (self.input, self.output, self.cache_read, self.cache_write),
            |tier| (tier.input, tier.output, tier.cache_read, tier.cache_write),
        );
        let total = input_tokens as f64 * input
            + output_tokens as f64 * output
            + cache_read_tokens as f64 * cache_read
            + cache_write_tokens as f64 * cache_write;
        total / 1_000_000.0
    }
}

/// A request header configured for one model.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelHeader {
    pub name: String,
    pub value: String,
}

impl fmt::Debug for ModelHeader {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ModelHeader")
            .field("name", &self.name)
            .field("value", &"[REDACTED]")
            .finish()
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ProviderKeyRecord {
    id: String,
    #[serde(default)]
    label: String,
    secret: String,
    #[serde(default = "default_true")]
    enabled: bool,
}

impl fmt::Debug for ProviderKeyRecord {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ProviderKeyRecord")
            .field("id", &self.id)
            .field("label", &self.label)
            .field("secret", &"[REDACTED]")
            .field("enabled", &self.enabled)
            .finish()
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CustomModelRecord {
    id: String,
    #[serde(default)]
    display_name: String,
    #[serde(default)]
    protocol: Option<ProtocolKind>,
    #[serde(default)]
    images: bool,
    #[serde(default)]
    max_output_tokens: Option<u64>,
    #[serde(default)]
    context_window: Option<u64>,
    #[serde(default)]
    price: Option<ModelPrice>,
    #[serde(default)]
    efforts: Option<Vec<String>>,
    #[serde(default = "default_true")]
    fast: bool,
    #[serde(default)]
    system_prompt: Option<String>,
    #[serde(default)]
    headers: Vec<ModelHeader>,
    #[serde(default = "default_true")]
    enabled: bool,
}

/// Redacted API key summary safe for UI rendering and snapshots.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProviderKeySnapshot {
    pub id: String,
    pub label: String,
    pub masked_secret: String,
    pub enabled: bool,
}

/// Model entry inside a custom provider snapshot.
#[derive(Clone, Debug, PartialEq)]
pub struct ProviderModelSnapshot {
    pub id: String,
    pub display_name: String,
    pub protocol: Option<ProtocolKind>,
    pub images: bool,
    pub max_output_tokens: Option<u64>,
    pub context_window: Option<u64>,
    pub price: Option<ModelPrice>,
    pub efforts: Option<Vec<String>>,
    pub fast: bool,
    pub system_prompt: Option<String>,
    pub headers: Vec<ModelHeader>,
    pub enabled: bool,
}

/// Redacted custom provider view safe for UI rendering.
#[derive(Clone, Debug, PartialEq)]
pub struct CustomProviderSnapshot {
    pub id: String,
    pub name: String,
    pub kind: ProviderKind,
    pub base_url: String,
    pub host: String,
    pub protocol: ProtocolKind,
    pub enabled: bool,
    pub keys: Vec<ProviderKeySnapshot>,
    pub models: Vec<ProviderModelSnapshot>,
    pub local_magpie: Option<LocalMagpieStatusSnapshot>,
}

/// Full redacted provider list snapshot.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct ProvidersSnapshotData {
    pub providers: Vec<CustomProviderSnapshot>,
}

/// Input payload for adding one or more models to a custom provider.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AddModelInput {
    pub id: String,
    #[serde(default)]
    pub display_name: String,
    #[serde(default)]
    pub protocol: Option<ProtocolKind>,
    #[serde(default)]
    pub images: bool,
    #[serde(default)]
    pub max_output_tokens: Option<u64>,
    #[serde(default)]
    pub context_window: Option<u64>,
    #[serde(default)]
    pub price: Option<ModelPrice>,
    #[serde(default)]
    pub efforts: Option<Vec<String>>,
    #[serde(default = "default_true")]
    pub fast: bool,
    #[serde(default)]
    pub system_prompt: Option<String>,
    #[serde(default)]
    pub headers: Vec<ModelHeader>,
}

impl Default for AddModelInput {
    fn default() -> Self {
        Self {
            id: String::new(),
            display_name: String::new(),
            protocol: None,
            images: false,
            max_output_tokens: None,
            context_window: None,
            price: None,
            efforts: None,
            fast: true,
            system_prompt: None,
            headers: Vec::new(),
        }
    }
}

/// One model's full configuration, from the editor's draft.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelUpdate {
    #[serde(rename = "id")]
    pub model_id: String,
    #[serde(default)]
    pub display_name: String,
    #[serde(default)]
    pub protocol: Option<ProtocolKind>,
    #[serde(default)]
    pub images: bool,
    #[serde(default)]
    pub max_output_tokens: Option<u64>,
    #[serde(default)]
    pub context_window: Option<u64>,
    #[serde(default)]
    pub price: Option<ModelPrice>,
    #[serde(default)]
    pub efforts: Option<Vec<String>>,
    #[serde(default = "default_true")]
    pub fast: bool,
    #[serde(default)]
    pub system_prompt: Option<String>,
    #[serde(default)]
    pub headers: Vec<ModelHeader>,
}

/// A validated model configuration, ready to be stored.
struct ModelFields {
    display_name: String,
    protocol: Option<ProtocolKind>,
    images: bool,
    max_output_tokens: Option<u64>,
    context_window: Option<u64>,
    price: Option<ModelPrice>,
    efforts: Option<Vec<String>>,
    fast: bool,
    system_prompt: Option<String>,
    headers: Vec<ModelHeader>,
}

impl ModelFields {
    fn apply(self, model: &mut CustomModelRecord) {
        model.display_name = self.display_name;
        model.protocol = self.protocol;
        model.images = self.images;
        model.max_output_tokens = self.max_output_tokens;
        model.context_window = self.context_window;
        model.price = self.price;
        model.efforts = self.efforts;
        model.fast = self.fast;
        model.system_prompt = self.system_prompt;
        model.headers = self.headers;
    }
}

#[expect(
    clippy::too_many_arguments,
    clippy::fn_params_excessive_bools,
    reason = "the model form's fields are exactly the stored record's: one parameter per column reads clearer than a parallel input struct only this function uses"
)]
fn validated_model_fields(
    display_name: &str,
    protocol: Option<ProtocolKind>,
    images: bool,
    max_output_tokens: Option<u64>,
    context_window: Option<u64>,
    price: Option<ModelPrice>,
    efforts: Option<Vec<String>>,
    fast: bool,
    system_prompt: Option<String>,
    headers: Vec<ModelHeader>,
) -> Result<ModelFields> {
    Ok(ModelFields {
        display_name: display_name.trim().to_owned(),
        protocol,
        images,
        max_output_tokens: positive_tokens(max_output_tokens),
        context_window: positive_tokens(context_window),
        price: clean_price(price)?,
        efforts: clean_efforts(efforts)?,
        fast,
        system_prompt: clean_prompt(system_prompt),
        headers: clean_headers(headers)?,
    })
}

fn positive_tokens(value: Option<u64>) -> Option<u64> {
    value.filter(|tokens| *tokens > 0)
}

const CANONICAL_EFFORTS: [&str; 5] = ["low", "medium", "high", "xhigh", "max"];

fn clean_efforts(efforts: Option<Vec<String>>) -> Result<Option<Vec<String>>> {
    let Some(efforts) = efforts else {
        return Ok(None);
    };
    let mut chosen = Vec::new();
    for effort in efforts {
        let effort = effort.trim().to_ascii_lowercase();
        if effort.is_empty() {
            continue;
        }
        if !CANONICAL_EFFORTS.contains(&effort.as_str()) {
            return Err(Error::Config(format!(
                "unknown reasoning effort '{effort}': expected one of {}",
                CANONICAL_EFFORTS.join(", ")
            )));
        }
        if !chosen.contains(&effort) {
            chosen.push(effort);
        }
    }
    if chosen.is_empty() {
        return Err(Error::Config(
            "a model's reasoning levels must not be empty".into(),
        ));
    }
    // The picker's order is canonical, not the order the editor sent.
    let ordered: Vec<String> = CANONICAL_EFFORTS
        .iter()
        .filter(|effort| chosen.iter().any(|item| item == **effort))
        .map(|effort| (*effort).to_owned())
        .collect();
    if ordered.len() == CANONICAL_EFFORTS.len() {
        Ok(None)
    } else {
        Ok(Some(ordered))
    }
}

fn clean_prompt(prompt: Option<String>) -> Option<String> {
    prompt
        .map(|prompt| prompt.trim().to_owned())
        .filter(|prompt| !prompt.is_empty())
}

fn clean_headers(headers: Vec<ModelHeader>) -> Result<Vec<ModelHeader>> {
    let mut cleaned = Vec::new();
    for header in headers {
        let name = header.name.trim();
        if name.is_empty() {
            continue;
        }
        let value = header.value.trim();
        if value.is_empty() {
            return Err(Error::Config(format!("model header '{name}' has no value")));
        }
        let name = axum::http::header::HeaderName::from_bytes(name.as_bytes())
            .map_err(|error| Error::Config(format!("invalid model header name: {error}")))?
            .to_string();
        axum::http::header::HeaderValue::from_bytes(value.as_bytes()).map_err(|error| {
            Error::Config(format!("invalid value for model header '{name}': {error}"))
        })?;
        if cleaned
            .iter()
            .any(|existing: &ModelHeader| existing.name.eq_ignore_ascii_case(&name))
        {
            return Err(Error::Config(format!(
                "model header '{name}' is configured twice"
            )));
        }
        cleaned.push(ModelHeader {
            name,
            value: value.to_owned(),
        });
    }
    Ok(cleaned)
}

fn clean_price(price: Option<ModelPrice>) -> Result<Option<ModelPrice>> {
    let Some(price) = price else {
        return Ok(None);
    };
    for (label, value) in [
        ("input", price.input),
        ("output", price.output),
        ("cache read", price.cache_read),
        ("cache write", price.cache_write),
    ] {
        if !value.is_finite() || value < 0.0 {
            return Err(Error::Config(format!(
                "a model's {label} price must be a number at or above 0"
            )));
        }
    }
    if let Some(value) = price.cache_write_1h
        && (!value.is_finite() || value < 0.0)
    {
        return Err(Error::Config(
            "a model's 1-hour cache write price must be a number at or above 0".into(),
        ));
    }
    let mut tiers = Vec::new();
    for tier in price.tiers {
        if tier.above == 0 {
            return Err(Error::Config(
                "a long-context price tier must start above 0 tokens".into(),
            ));
        }
        for (label, value) in [
            ("input", tier.input),
            ("output", tier.output),
            ("cache read", tier.cache_read),
            ("cache write", tier.cache_write),
        ] {
            if !value.is_finite() || value < 0.0 {
                return Err(Error::Config(format!(
                    "a long-context {label} price must be a number at or above 0"
                )));
            }
        }
        if tiers
            .iter()
            .any(|existing: &ModelPriceTier| existing.above == tier.above)
        {
            return Err(Error::Config(format!(
                "a long-context price tier starting above {} tokens is configured twice",
                tier.above
            )));
        }
        tiers.push(tier);
    }
    tiers.sort_by_key(|tier| tier.above);
    Ok(Some(ModelPrice {
        input: price.input,
        output: price.output,
        cache_read: price.cache_read,
        cache_write: price.cache_write,
        cache_write_1h: price.cache_write_1h,
        tiers,
    }))
}

/// Resolved target for an upstream inference call.
pub(super) struct ResolvedCallTarget {
    pub base_url: String,
    pub protocol: ProtocolKind,
    pub upstream_model_id: String,
    pub max_output_tokens: Option<u64>,
    pub context_window: Option<u64>,
    pub system_prompt: Option<String>,
    pub headers: Vec<ModelHeader>,
    pub secret: String,
}

impl fmt::Debug for ResolvedCallTarget {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ResolvedCallTarget")
            .field("base_url", &self.base_url)
            .field("protocol", &self.protocol)
            .field("upstream_model_id", &self.upstream_model_id)
            .field("max_output_tokens", &self.max_output_tokens)
            .field("context_window", &self.context_window)
            .field(
                "system_prompt",
                &self.system_prompt.as_ref().map(|_| "[set]"),
            )
            .field("header_count", &self.headers.len())
            .field("secret", &"[REDACTED]")
            .finish()
    }
}

/// Resolved credentials for one model test.
pub(super) struct ResolvedTestTarget {
    pub base_url: String,
    pub protocol: ProtocolKind,
    pub upstream_model_id: String,
    pub secret: String,
}

impl fmt::Debug for ResolvedTestTarget {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ResolvedTestTarget")
            .field("base_url", &self.base_url)
            .field("protocol", &self.protocol)
            .field("upstream_model_id", &self.upstream_model_id)
            .field("secret", &"[REDACTED]")
            .finish()
    }
}

/// Resolved credentials for fetching `/models`.
pub(super) struct ResolvedFetchTarget {
    pub base_url: String,
    pub protocol: ProtocolKind,
    pub secret: String,
}

impl fmt::Debug for ResolvedFetchTarget {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ResolvedFetchTarget")
            .field("base_url", &self.base_url)
            .field("protocol", &self.protocol)
            .field("secret", &"[REDACTED]")
            .finish()
    }
}

pub(super) struct Store {
    path: PathBuf,
    file: RwLock<ProvidersFile>,
    persist_lock: Mutex<()>,
    round_robin: Mutex<HashMap<String, usize>>,
}

impl Store {
    pub(super) fn managed() -> Result<Self> {
        let dir = crate::storage::data_dir()?;
        Ok(Self::open(dir.join(STORE_FILENAME))?.with_local_magpie())
    }

    pub(super) fn open(path: PathBuf) -> Result<Self> {
        let file = load_file(&path)?;
        Ok(Self {
            path,
            file: RwLock::new(file),
            persist_lock: Mutex::new(()),
            round_robin: Mutex::new(HashMap::new()),
        })
    }

    pub(super) fn snapshot(&self) -> ProvidersSnapshotData {
        let guard = self.file.read();
        ProvidersSnapshotData {
            providers: guard.providers.iter().map(snapshot_provider).collect(),
        }
    }

    pub(super) fn configured_models(&self) -> Vec<CatalogModel> {
        let guard = self.file.read();
        let mut models = Vec::new();
        for provider in &guard.providers {
            if provider.kind != ProviderKind::Custom
                || !provider.enabled
                || !provider.keys.iter().any(|key| key.enabled)
            {
                continue;
            }
            for model in &provider.models {
                if !model.enabled {
                    continue;
                }
                models.push(catalog_model(provider, model));
            }
        }
        models
    }

    pub(super) fn model(&self, id: &str) -> Option<CatalogModel> {
        let parsed = parse_custom_model_id(id)?;
        let guard = self.file.read();
        let provider = guard
            .providers
            .iter()
            .find(|item| item.id == parsed.provider && item.kind == ProviderKind::Custom)?;
        if !provider.enabled || !provider.keys.iter().any(|key| key.enabled) {
            return None;
        }
        let model = provider
            .models
            .iter()
            .find(|item| item.enabled && item.id == parsed.model)?;
        Some(catalog_model(provider, model))
    }

    pub(super) fn resolve_call(&self, custom_id: &str) -> Result<ResolvedCallTarget> {
        let parsed = parse_custom_model_id(custom_id)
            .ok_or_else(|| Error::Provider(format!("invalid custom model ID: {custom_id}")))?;
        let guard = self.file.read();
        let provider = guard
            .providers
            .iter()
            .find(|item| item.id == parsed.provider)
            .ok_or_else(|| {
                Error::NotFound(format!("custom provider '{}' not found", parsed.provider))
            })?;
        if provider.kind != ProviderKind::Custom {
            return Err(Error::NotFound(format!(
                "custom provider '{}' not found",
                parsed.provider
            )));
        }
        if !provider.enabled {
            return Err(Error::Config(format!(
                "custom provider '{}' is disabled",
                provider.name
            )));
        }
        let model = provider
            .models
            .iter()
            .find(|item| item.id == parsed.model)
            .ok_or_else(|| Error::NotFound(format!("custom model '{custom_id}' not found")))?;
        if !model.enabled {
            return Err(Error::Config(format!(
                "custom model '{}' is disabled",
                model.id
            )));
        }
        let key = self.pick_enabled_key(provider)?;
        Ok(ResolvedCallTarget {
            base_url: provider.base_url.clone(),
            protocol: model.protocol.unwrap_or(provider.protocol),
            upstream_model_id: model.id.clone(),
            max_output_tokens: model.max_output_tokens,
            context_window: model.context_window,
            system_prompt: model.system_prompt.clone(),
            headers: model.headers.clone(),
            secret: key.secret.clone(),
        })
    }

    /// The target a single-model test asks, whether or not the model or its
    /// provider is switched on: testing a disabled model is how it is checked
    /// before it is enabled. A provider with no enabled key still cannot ask.
    pub(super) fn resolve_test(
        &self,
        provider_id: &str,
        model_id: &str,
    ) -> Result<ResolvedTestTarget> {
        let guard = self.file.read();
        let provider = guard
            .providers
            .iter()
            .find(|item| item.id == provider_id)
            .ok_or_else(|| Error::NotFound(format!("custom provider '{provider_id}' not found")))?;
        if provider.kind != ProviderKind::Custom {
            return Err(Error::NotFound(format!(
                "custom provider '{provider_id}' not found"
            )));
        }
        let model = provider
            .models
            .iter()
            .find(|item| item.id == model_id)
            .ok_or_else(|| {
                Error::NotFound(format!("custom model '{provider_id}/{model_id}' not found"))
            })?;
        let key = self.pick_enabled_key(provider)?;
        Ok(ResolvedTestTarget {
            base_url: provider.base_url.clone(),
            protocol: model.protocol.unwrap_or(provider.protocol),
            upstream_model_id: model.id.clone(),
            secret: key.secret.clone(),
        })
    }

    /// What one model charges, when it has a price configured.
    pub(super) fn price(&self, model_hash: &str) -> Option<ModelPrice> {
        let parsed = parse_custom_model_id(model_hash)?;
        let guard = self.file.read();
        let provider = guard
            .providers
            .iter()
            .find(|item| item.id == parsed.provider && item.kind == ProviderKind::Custom)?;
        provider
            .models
            .iter()
            .find(|item| item.id == parsed.model)
            .and_then(|model| model.price.clone())
    }

    pub(super) fn resolve_fetch(&self, provider_id: &str) -> Result<ResolvedFetchTarget> {
        let guard = self.file.read();
        let provider = guard
            .providers
            .iter()
            .find(|item| item.id == provider_id)
            .ok_or_else(|| Error::NotFound(format!("custom provider '{provider_id}' not found")))?;
        reject_read_only_provider(provider)?;
        let key = self.pick_enabled_key(provider)?;
        Ok(ResolvedFetchTarget {
            base_url: provider.base_url.clone(),
            protocol: provider.protocol,
            secret: key.secret.clone(),
        })
    }

    fn pick_enabled_key<'a>(
        &self,
        provider: &'a CustomProviderRecord,
    ) -> Result<&'a ProviderKeyRecord> {
        let enabled: Vec<&ProviderKeyRecord> =
            provider.keys.iter().filter(|key| key.enabled).collect();
        if enabled.is_empty() {
            return Err(Error::Config(format!(
                "custom provider '{}' has no enabled API key",
                provider.name
            )));
        }
        let mut counters = self.round_robin.lock();
        let cursor = counters.entry(provider.id.clone()).or_insert(0);
        let index = *cursor % enabled.len();
        *cursor = cursor.wrapping_add(1);
        Ok(enabled[index])
    }

    pub(super) fn create_provider(
        &self,
        name: &str,
        base_url: &str,
        protocol: ProtocolKind,
        initial_key_label: Option<&str>,
        initial_key_secret: Option<&str>,
    ) -> Result<(String, ProvidersSnapshotData)> {
        let name = required_name(name, "provider name")?;
        let base_url = normalize_base_url(base_url)?;
        let mut keys = Vec::new();
        if let Some(secret) = initial_key_secret.map(str::trim).filter(|s| !s.is_empty()) {
            keys.push(ProviderKeyRecord {
                id: uuid::Uuid::new_v4().to_string(),
                label: initial_key_label
                    .map(str::trim)
                    .unwrap_or_default()
                    .to_owned(),
                secret: secret.to_owned(),
                enabled: true,
            });
        }
        let now = crate::time::now_ms();
        let id = uuid::Uuid::new_v4().to_string();
        let record = CustomProviderRecord {
            id: id.clone(),
            name,
            kind: ProviderKind::Custom,
            base_url,
            protocol,
            enabled: true,
            magpie_config_dir: None,
            magpie_cache_dir: None,
            keys,
            models: Vec::new(),
            created_at_ms: now,
            updated_at_ms: now,
        };
        let snapshot = self.mutate(|file| {
            file.providers.push(record);
            Ok(())
        })?;
        Ok((id, snapshot))
    }

    pub(super) fn local_magpie_config(&self) -> Option<LocalMagpieConfig> {
        let guard = self.file.read();
        guard
            .providers
            .iter()
            .find(|item| item.kind == ProviderKind::LocalMagpie)
            .map(|item| LocalMagpieConfig {
                config_dir: item.magpie_config_dir.clone(),
                cache_dir: item.magpie_cache_dir.clone(),
            })
    }

    pub(super) fn local_magpie_meta(&self) -> Option<(String, bool)> {
        let guard = self.file.read();
        guard
            .providers
            .iter()
            .find(|item| item.kind == ProviderKind::LocalMagpie)
            .map(|item| (item.name.clone(), item.enabled))
    }

    pub(super) fn with_local_magpie(mut self) -> Self {
        let providers = &mut self.file.get_mut().providers;
        if !providers
            .iter()
            .any(|item| item.kind == ProviderKind::LocalMagpie)
        {
            let now = crate::time::now_ms();
            providers.push(CustomProviderRecord {
                id: LOCAL_MAGPIE_PROVIDER_ID.to_owned(),
                name: LOCAL_MAGPIE_DEFAULT_NAME.to_owned(),
                kind: ProviderKind::LocalMagpie,
                base_url: LOCAL_MAGPIE_DEFAULT_URL.to_owned(),
                protocol: ProtocolKind::OpenAiChat,
                enabled: false,
                magpie_config_dir: None,
                magpie_cache_dir: None,
                keys: Vec::new(),
                models: Vec::new(),
                created_at_ms: now,
                updated_at_ms: now,
            });
        }
        self
    }

    pub(super) fn update_local_magpie(
        &self,
        provider_id: &str,
        name: &str,
        config_dir: Option<&str>,
        cache_dir: Option<&str>,
    ) -> Result<ProvidersSnapshotData> {
        let name = required_name(name, "provider name")?;
        let config_dir = clean_optional_dir(config_dir);
        let cache_dir = clean_optional_dir(cache_dir);
        self.mutate(|file| {
            let provider = find_provider_mut(file, provider_id)?;
            if provider.kind != ProviderKind::LocalMagpie {
                return Err(Error::Config(format!(
                    "provider '{provider_id}' is not Local Magpie"
                )));
            }
            provider.name = name;
            provider.magpie_config_dir = config_dir;
            provider.magpie_cache_dir = cache_dir;
            provider.updated_at_ms = crate::time::now_ms();
            Ok(())
        })
    }

    pub(super) fn update_provider(
        &self,
        provider_id: &str,
        name: &str,
        base_url: &str,
        protocol: ProtocolKind,
    ) -> Result<ProvidersSnapshotData> {
        let name = required_name(name, "provider name")?;
        let base_url = normalize_base_url(base_url)?;
        self.mutate(|file| {
            let provider = find_provider_mut(file, provider_id)?;
            reject_read_only_provider(provider)?;
            provider.name = name;
            provider.base_url = base_url;
            provider.protocol = protocol;
            provider.updated_at_ms = crate::time::now_ms();
            Ok(())
        })
    }

    pub(super) fn set_provider_enabled(
        &self,
        provider_id: &str,
        state: Toggle,
    ) -> Result<ProvidersSnapshotData> {
        self.mutate(|file| {
            let provider = find_provider_mut(file, provider_id)?;
            provider.enabled = state.is_enabled();
            provider.updated_at_ms = crate::time::now_ms();
            Ok(())
        })
    }

    pub(super) fn delete_provider(&self, provider_id: &str) -> Result<ProvidersSnapshotData> {
        let snapshot = self.mutate(|file| {
            reject_read_only_provider(find_provider_mut(file, provider_id)?)?;
            file.providers.retain(|item| item.id != provider_id);
            Ok(())
        })?;
        self.round_robin.lock().remove(provider_id);
        Ok(snapshot)
    }

    pub(super) fn add_key(
        &self,
        provider_id: &str,
        label: &str,
        secret: &str,
    ) -> Result<ProvidersSnapshotData> {
        let secret = required_name(secret, "API key")?;
        let label = label.trim().to_owned();
        self.mutate(|file| {
            let provider = find_provider_mut(file, provider_id)?;
            reject_read_only_provider(provider)?;
            provider.keys.push(ProviderKeyRecord {
                id: uuid::Uuid::new_v4().to_string(),
                label,
                secret,
                enabled: true,
            });
            provider.updated_at_ms = crate::time::now_ms();
            Ok(())
        })
    }

    pub(super) fn update_key(
        &self,
        provider_id: &str,
        key_id: &str,
        label: &str,
        secret: Option<&str>,
    ) -> Result<ProvidersSnapshotData> {
        let label = label.trim().to_owned();
        let next_secret = secret
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        self.mutate(|file| {
            let provider = find_provider_mut(file, provider_id)?;
            reject_read_only_provider(provider)?;
            let key = find_key_mut(provider, key_id)?;
            key.label = label;
            if let Some(secret) = next_secret {
                key.secret = secret;
            }
            provider.updated_at_ms = crate::time::now_ms();
            Ok(())
        })
    }

    pub(super) fn set_key_enabled(
        &self,
        provider_id: &str,
        key_id: &str,
        state: Toggle,
    ) -> Result<ProvidersSnapshotData> {
        self.mutate(|file| {
            let provider = find_provider_mut(file, provider_id)?;
            reject_read_only_provider(provider)?;
            let key = find_key_mut(provider, key_id)?;
            key.enabled = state.is_enabled();
            provider.updated_at_ms = crate::time::now_ms();
            Ok(())
        })
    }

    pub(super) fn remove_key(
        &self,
        provider_id: &str,
        key_id: &str,
    ) -> Result<ProvidersSnapshotData> {
        self.mutate(|file| {
            let provider = find_provider_mut(file, provider_id)?;
            reject_read_only_provider(provider)?;
            let before = provider.keys.len();
            provider.keys.retain(|key| key.id != key_id);
            if provider.keys.len() == before {
                return Err(Error::NotFound(format!("API key '{key_id}' not found")));
            }
            provider.updated_at_ms = crate::time::now_ms();
            Ok(())
        })
    }

    pub(super) fn add_models(
        &self,
        provider_id: &str,
        models: Vec<AddModelInput>,
    ) -> Result<ProvidersSnapshotData> {
        let mut normalized = Vec::with_capacity(models.len());
        for item in models {
            let id = required_name(&item.id, "model ID")?;
            let fields = validated_model_fields(
                &item.display_name,
                item.protocol,
                item.images,
                item.max_output_tokens,
                item.context_window,
                item.price,
                item.efforts,
                item.fast,
                item.system_prompt,
                item.headers,
            )?;
            let mut record = CustomModelRecord {
                id,
                display_name: String::new(),
                protocol: None,
                images: false,
                max_output_tokens: None,
                context_window: None,
                price: None,
                efforts: None,
                fast: true,
                system_prompt: None,
                headers: Vec::new(),
                enabled: true,
            };
            fields.apply(&mut record);
            normalized.push(record);
        }
        self.mutate(|file| {
            let provider = find_provider_mut(file, provider_id)?;
            reject_read_only_provider(provider)?;
            for item in normalized {
                if !provider
                    .models
                    .iter()
                    .any(|existing| existing.id == item.id)
                {
                    provider.models.push(item);
                }
            }
            provider.updated_at_ms = crate::time::now_ms();
            Ok(())
        })
    }

    /// Applies the editor's model drafts in one atomic write: a single
    /// invalid model leaves every draft on disk as it was.
    pub(super) fn update_models(
        &self,
        provider_id: &str,
        updates: Vec<ModelUpdate>,
    ) -> Result<ProvidersSnapshotData> {
        let mut normalized = Vec::with_capacity(updates.len());
        for update in updates {
            if normalized
                .iter()
                .any(|(model_id, _): &(String, ModelFields)| *model_id == update.model_id)
            {
                return Err(Error::Config(format!(
                    "model '{}' is updated twice",
                    update.model_id
                )));
            }
            let fields = validated_model_fields(
                &update.display_name,
                update.protocol,
                update.images,
                update.max_output_tokens,
                update.context_window,
                update.price,
                update.efforts,
                update.fast,
                update.system_prompt,
                update.headers,
            )?;
            normalized.push((update.model_id, fields));
        }
        self.mutate(|file| {
            let provider = find_provider_mut(file, provider_id)?;
            reject_read_only_provider(provider)?;
            for (model_id, fields) in normalized {
                let model = find_model_mut(provider, &model_id)?;
                fields.apply(model);
            }
            provider.updated_at_ms = crate::time::now_ms();
            Ok(())
        })
    }

    pub(super) fn set_model_enabled(
        &self,
        provider_id: &str,
        model_id: &str,
        state: Toggle,
    ) -> Result<ProvidersSnapshotData> {
        self.mutate(|file| {
            let provider = find_provider_mut(file, provider_id)?;
            reject_read_only_provider(provider)?;
            let model = find_model_mut(provider, model_id)?;
            model.enabled = state.is_enabled();
            provider.updated_at_ms = crate::time::now_ms();
            Ok(())
        })
    }

    /// Switches every listed model on or off in one atomic write: a single
    /// unknown id leaves the whole group as it was.
    pub(super) fn set_models_enabled(
        &self,
        provider_id: &str,
        model_ids: &[String],
        state: Toggle,
    ) -> Result<ProvidersSnapshotData> {
        self.mutate(|file| {
            let provider = find_provider_mut(file, provider_id)?;
            reject_read_only_provider(provider)?;
            let enabled = state.is_enabled();
            for model_id in model_ids {
                let model = find_model_mut(provider, model_id)?;
                model.enabled = enabled;
            }
            provider.updated_at_ms = crate::time::now_ms();
            Ok(())
        })
    }

    pub(super) fn remove_model(
        &self,
        provider_id: &str,
        model_id: &str,
    ) -> Result<ProvidersSnapshotData> {
        self.mutate(|file| {
            let provider = find_provider_mut(file, provider_id)?;
            reject_read_only_provider(provider)?;
            let before = provider.models.len();
            provider.models.retain(|model| model.id != model_id);
            if provider.models.len() == before {
                return Err(Error::NotFound(format!("model '{model_id}' not found")));
            }
            provider.updated_at_ms = crate::time::now_ms();
            Ok(())
        })
    }

    fn mutate<F>(&self, update: F) -> Result<ProvidersSnapshotData>
    where
        F: FnOnce(&mut ProvidersFile) -> Result<()>,
    {
        let _persist = self.persist_lock.lock();
        let mut next = self.file.read().clone();
        next.version = STORE_VERSION;
        update(&mut next)?;
        sanitize_local_magpie_records(&mut next);
        let mut bytes = serde_json::to_vec_pretty(&next)?;
        bytes.push(b'\n');
        crate::storage::write_with_mode(&self.path, &bytes, 0o600)?;
        let snapshot = ProvidersSnapshotData {
            providers: next.providers.iter().map(snapshot_provider).collect(),
        };
        *self.file.write() = next;
        Ok(snapshot)
    }
}

fn load_file(path: &Path) -> Result<ProvidersFile> {
    match fs::metadata(path) {
        Ok(meta) if meta.len() > MAX_STORED_FILE_BYTES => {
            return Err(Error::Storage(format!(
                "providers file {} exceeds {} bytes",
                path.display(),
                MAX_STORED_FILE_BYTES
            )));
        }
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(ProvidersFile {
                version: STORE_VERSION,
                providers: Vec::new(),
            });
        }
        Err(error) => return Err(error.into()),
    }
    let raw = fs::read_to_string(path)?;
    let mut file: ProvidersFile = serde_json::from_str(&raw).map_err(|error| {
        Error::Storage(format!(
            "cannot parse custom providers file {}: {error}",
            path.display()
        ))
    })?;
    sanitize_local_magpie_records(&mut file);
    Ok(file)
}

fn sanitize_local_magpie_records(file: &mut ProvidersFile) {
    for provider in &mut file.providers {
        if provider.kind == ProviderKind::LocalMagpie {
            provider.keys.clear();
            provider.models.clear();
        }
    }
}

fn reject_read_only_provider(provider: &CustomProviderRecord) -> Result<()> {
    if provider.kind == ProviderKind::LocalMagpie {
        return Err(Error::Config(
            "Local Magpie models are read-only and synced from Magpie".into(),
        ));
    }
    Ok(())
}

fn clean_optional_dir(raw: Option<&str>) -> Option<String> {
    raw.map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
}

fn find_provider_mut<'a>(
    file: &'a mut ProvidersFile,
    provider_id: &str,
) -> Result<&'a mut CustomProviderRecord> {
    file.providers
        .iter_mut()
        .find(|item| item.id == provider_id)
        .ok_or_else(|| Error::NotFound(format!("custom provider '{provider_id}' not found")))
}

fn find_key_mut<'a>(
    provider: &'a mut CustomProviderRecord,
    key_id: &str,
) -> Result<&'a mut ProviderKeyRecord> {
    provider
        .keys
        .iter_mut()
        .find(|key| key.id == key_id)
        .ok_or_else(|| Error::NotFound(format!("API key '{key_id}' not found")))
}

fn find_model_mut<'a>(
    provider: &'a mut CustomProviderRecord,
    model_id: &str,
) -> Result<&'a mut CustomModelRecord> {
    provider
        .models
        .iter_mut()
        .find(|model| model.id == model_id)
        .ok_or_else(|| Error::NotFound(format!("model '{model_id}' not found")))
}

fn required_name(raw: &str, label: &str) -> Result<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(Error::Config(format!("{label} must not be empty")));
    }
    Ok(trimmed.to_owned())
}

pub(crate) fn normalize_base_url(raw: &str) -> Result<String> {
    let trimmed = raw.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return Err(Error::Config("provider base URL must not be empty".into()));
    }
    let parsed = Url::parse(trimmed)
        .map_err(|error| Error::Config(format!("invalid provider base URL: {error}")))?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err(Error::Config(
            "provider base URL must use http or https".into(),
        ));
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(Error::Config(
            "provider base URL must not contain credentials".into(),
        ));
    }
    if parsed.host_str().is_none_or(str::is_empty) {
        return Err(Error::Config("provider base URL must have a host".into()));
    }
    Ok(trimmed.to_owned())
}

#[must_use]
pub(crate) fn host_label(base_url: &str) -> String {
    let Ok(parsed) = Url::parse(base_url) else {
        return base_url.to_owned();
    };
    let Some(host) = parsed.host_str() else {
        return base_url.to_owned();
    };
    match parsed.port() {
        Some(port) => format!("{host}:{port}"),
        None => host.to_owned(),
    }
}

#[must_use]
pub(crate) fn mask_secret(secret: &str) -> String {
    let trimmed = secret.trim();
    let count = trimmed.chars().count();
    if count <= 8 {
        return "••••".to_owned();
    }
    let prefix: String = trimmed.chars().take(4).collect();
    let suffix: String = trimmed
        .chars()
        .rev()
        .take(4)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    format!("{prefix}…{suffix}")
}

fn snapshot_provider(provider: &CustomProviderRecord) -> CustomProviderSnapshot {
    CustomProviderSnapshot {
        id: provider.id.clone(),
        name: provider.name.clone(),
        kind: provider.kind,
        base_url: provider.base_url.clone(),
        host: host_label(&provider.base_url),
        protocol: provider.protocol,
        enabled: provider.enabled,
        keys: provider
            .keys
            .iter()
            .map(|key| ProviderKeySnapshot {
                id: key.id.clone(),
                label: key.label.clone(),
                masked_secret: mask_secret(&key.secret),
                enabled: key.enabled,
            })
            .collect(),
        models: provider
            .models
            .iter()
            .map(|model| ProviderModelSnapshot {
                id: model.id.clone(),
                display_name: model.display_name.clone(),
                protocol: model.protocol,
                images: model.images,
                max_output_tokens: model.max_output_tokens,
                context_window: model.context_window,
                price: model.price.clone(),
                efforts: model.efforts.clone(),
                fast: model.fast,
                system_prompt: model.system_prompt.clone(),
                headers: model.headers.clone(),
                enabled: model.enabled,
            })
            .collect(),
        local_magpie: None,
    }
}

struct CatalogModelSpec<'a> {
    provider_id: &'a str,
    provider_name: &'a str,
    base_url: &'a str,
    model_id: &'a str,
    display_name: &'a str,
    max_output_tokens: Option<u64>,
    images: bool,
    context_window: Option<u64>,
    efforts: Option<&'a [String]>,
    fast: bool,
}

pub(super) fn catalog_model_from_snapshot(
    provider_id: &str,
    provider_name: &str,
    base_url: &str,
    model: &ProviderModelSnapshot,
) -> CatalogModel {
    build_catalog_model(&CatalogModelSpec {
        provider_id,
        provider_name,
        base_url,
        model_id: &model.id,
        display_name: &model.display_name,
        max_output_tokens: model.max_output_tokens,
        images: model.images,
        context_window: model.context_window,
        efforts: model.efforts.as_deref(),
        fast: model.fast,
    })
}

fn catalog_model(provider: &CustomProviderRecord, model: &CustomModelRecord) -> CatalogModel {
    build_catalog_model(&CatalogModelSpec {
        provider_id: &provider.id,
        provider_name: &provider.name,
        base_url: &provider.base_url,
        model_id: &model.id,
        display_name: &model.display_name,
        max_output_tokens: model.max_output_tokens,
        images: model.images,
        context_window: model.context_window,
        efforts: model.efforts.as_deref(),
        fast: model.fast,
    })
}

fn build_catalog_model(spec: &CatalogModelSpec<'_>) -> CatalogModel {
    let trimmed = spec.display_name.trim();
    let label = if trimmed.is_empty() {
        spec.model_id
    } else {
        trimmed
    };
    CatalogModel {
        id: custom_model_id(spec.provider_id, spec.model_id),
        model_id: spec.model_id.to_owned(),
        // The picker already groups by vendor, so the model label stays the
        // model's own display name: no provider suffix ("… · magpie").
        display_name: label.to_owned(),
        description: Some(format!(
            "{} ({})",
            spec.provider_name,
            host_label(spec.base_url)
        )),
        provider_type: spec.provider_name.to_owned(),
        max_output_tokens: spec.max_output_tokens,
        images: spec.images,
        context_window: spec.context_window,
        efforts: spec.efforts.map(<[String]>::to_vec),
        fast: spec.fast,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_store() -> (tempfile::TempDir, Store) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("providers.json")).unwrap();
        (dir, store)
    }

    #[test]
    fn builtin_local_magpie_defaults_off_and_keeps_its_saved_switch() {
        let (dir, store) = temp_store();
        let store = store.with_local_magpie();
        let snapshot = store.snapshot();
        assert_eq!(snapshot.providers.len(), 1);
        assert_eq!(snapshot.providers[0].id, LOCAL_MAGPIE_PROVIDER_ID);
        assert!(!snapshot.providers[0].enabled);

        store
            .set_provider_enabled(LOCAL_MAGPIE_PROVIDER_ID, Toggle::Enabled)
            .unwrap();
        let reopened = Store::open(dir.path().join("providers.json"))
            .unwrap()
            .with_local_magpie();
        let snapshot = reopened.snapshot();
        assert_eq!(snapshot.providers.len(), 1);
        assert!(snapshot.providers[0].enabled);
    }

    #[test]
    fn masks_secrets_and_redacts_debug() {
        assert_eq!(mask_secret("sk-1234567890abcd"), "sk-1…abcd");
        assert_eq!(mask_secret("short"), "••••");
        assert_eq!(mask_secret("12345678"), "••••");
        let record = ProviderKeyRecord {
            id: "k1".into(),
            label: "main".into(),
            secret: "sk-super-secret-value".into(),
            enabled: true,
        };
        let formatted = format!("{record:?}");
        assert!(!formatted.contains("sk-super-secret-value"));
        assert!(formatted.contains("[REDACTED]"));
    }

    #[test]
    fn normalizes_and_validates_base_urls() {
        assert_eq!(
            normalize_base_url(" https://api.openai.com/v1/ ").unwrap(),
            "https://api.openai.com/v1"
        );
        assert_eq!(host_label("https://aihub.dog/v1"), "aihub.dog");
        assert_eq!(host_label("http://127.0.0.1:3425"), "127.0.0.1:3425");
        assert!(normalize_base_url("ftp://example.com").is_err());
        assert!(normalize_base_url("https://user:pass@example.com").is_err());
        assert!(normalize_base_url("not-a-url").is_err());
    }

    #[test]
    fn persists_round_trips_and_rotates_enabled_keys() {
        let (dir, store) = temp_store();
        let (id, snap) = store
            .create_provider(
                "aihub-openai",
                "https://aihub.dog/v1/",
                ProtocolKind::OpenAiChat,
                Some("主密钥"),
                Some("sk-first-key-1111"),
            )
            .unwrap();
        assert_eq!(snap.providers.len(), 1);
        assert_eq!(snap.providers[0].base_url, "https://aihub.dog/v1");
        assert_eq!(snap.providers[0].keys[0].masked_secret, "sk-f…1111");

        let snap = store
            .add_key(&id, "备用密钥", "sk-second-key-2222")
            .unwrap();
        let first_key_id = snap.providers[0].keys[0].id.clone();

        store
            .add_models(
                &id,
                vec![AddModelInput {
                    id: "gpt-5".into(),
                    display_name: "GPT-5".into(),
                    protocol: Some(ProtocolKind::OpenAiResponses),
                    images: true,
                    max_output_tokens: Some(16_384),
                    ..AddModelInput::default()
                }],
            )
            .unwrap();

        let full_id = custom_model_id(&id, "gpt-5");
        let first = store.resolve_call(&full_id).unwrap();
        let second = store.resolve_call(&full_id).unwrap();
        let third = store.resolve_call(&full_id).unwrap();
        assert_eq!(first.secret, "sk-first-key-1111");
        assert_eq!(second.secret, "sk-second-key-2222");
        assert_eq!(third.secret, "sk-first-key-1111");
        assert_eq!(first.protocol, ProtocolKind::OpenAiResponses);

        store
            .set_key_enabled(&id, &first_key_id, Toggle::Disabled)
            .unwrap();
        let fourth = store.resolve_call(&full_id).unwrap();
        assert_eq!(fourth.secret, "sk-second-key-2222");

        // Re-open from disk and check mode + catalog filtering.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(dir.path().join("providers.json"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600);
        }
        let reopened = Store::open(dir.path().join("providers.json")).unwrap();
        let catalog = reopened.configured_models();
        assert_eq!(catalog.len(), 1);
        assert_eq!(catalog[0].id, full_id);
        assert_eq!(catalog[0].display_name, "GPT-5");
    }

    #[test]
    fn hides_models_when_provider_disabled_or_without_enabled_keys() {
        let (_dir, store) = temp_store();
        let (id, _) = store
            .create_provider(
                "no-key",
                "https://example.com",
                ProtocolKind::Anthropic,
                None,
                None,
            )
            .unwrap();
        store
            .add_models(
                &id,
                vec![AddModelInput {
                    id: "claude-sonnet-4-5".into(),
                    display_name: "Sonnet 4.5".into(),
                    protocol: None,
                    images: true,
                    max_output_tokens: None,
                    ..AddModelInput::default()
                }],
            )
            .unwrap();
        assert!(
            store.configured_models().is_empty(),
            "a provider with no enabled models configures none"
        );
        assert!(
            store
                .resolve_call(&custom_model_id(&id, "claude-sonnet-4-5"))
                .is_err()
        );

        let snap = store.add_key(&id, "k1", "sk-ant-1234567890").unwrap();
        assert_eq!(store.configured_models().len(), 1);
        assert_eq!(snap.providers[0].keys.len(), 1);

        store.set_provider_enabled(&id, Toggle::Disabled).unwrap();
        assert!(
            store.configured_models().is_empty(),
            "a disabled provider configures no models"
        );
    }

    fn update(model_id: &str) -> ModelUpdate {
        ModelUpdate {
            model_id: model_id.into(),
            display_name: model_id.into(),
            protocol: None,
            images: false,
            max_output_tokens: None,
            context_window: None,
            price: None,
            efforts: None,
            fast: true,
            system_prompt: None,
            headers: Vec::new(),
        }
    }

    #[test]
    fn persists_extended_model_fields_into_catalog_and_calls() {
        let (dir, store) = temp_store();
        let (id, _) = store
            .create_provider(
                "extended",
                "https://example.com/v1",
                ProtocolKind::OpenAiChat,
                None,
                None,
            )
            .unwrap();
        store.add_key(&id, "k1", "sk-1234567890").unwrap();
        store
            .add_models(
                &id,
                vec![AddModelInput {
                    id: "gpt-5".into(),
                    display_name: "GPT-5".into(),
                    images: true,
                    max_output_tokens: Some(8192),
                    context_window: Some(1_000_000),
                    price: Some(ModelPrice {
                        input: 2.5,
                        output: 10.0,
                        cache_read: 0.5,
                        cache_write: 3.0,
                        cache_write_1h: Some(4.0),
                        tiers: vec![ModelPriceTier {
                            above: 400_000,
                            input: 5.0,
                            output: 20.0,
                            cache_read: 1.0,
                            cache_write: 6.0,
                        }],
                    }),
                    efforts: Some(vec!["high".into(), "low".into(), "high".into()]),
                    fast: false,
                    system_prompt: Some("  Be terse.  ".into()),
                    headers: vec![ModelHeader {
                        name: "X-Trace".into(),
                        value: "on".into(),
                    }],
                    ..AddModelInput::default()
                }],
            )
            .unwrap();

        let snapshot = store.snapshot();
        let model = &snapshot.providers[0].models[0];
        assert_eq!(model.context_window, Some(1_000_000));
        assert_eq!(model.efforts, Some(vec!["low".into(), "high".into()]));
        assert!(!model.fast);
        assert_eq!(model.system_prompt.as_deref(), Some("Be terse."));
        assert_eq!(
            model.headers,
            vec![ModelHeader {
                name: "x-trace".into(),
                value: "on".into(),
            }]
        );
        assert_eq!(model.price.as_ref().unwrap().cache_write_1h, Some(4.0));

        let full_id = custom_model_id(&id, "gpt-5");
        let catalog = store.configured_models();
        assert_eq!(catalog[0].context_window, Some(1_000_000));
        assert_eq!(catalog[0].efforts, Some(vec!["low".into(), "high".into()]));
        assert!(!catalog[0].fast);

        let target = store.resolve_call(&full_id).unwrap();
        assert_eq!(target.context_window, Some(1_000_000));
        assert_eq!(target.system_prompt.as_deref(), Some("Be terse."));
        assert_eq!(target.headers[0].name, "x-trace");

        // The price survives a restart for the call log's estimate.
        let reopened = Store::open(dir.path().join("providers.json")).unwrap();
        let price = reopened.price(&full_id).unwrap();
        assert!((price.output - 10.0).abs() < 1e-9);
        assert_eq!(price.tiers[0].above, 400_000);
        assert!((price.cost_usd(500_000, 1_000, 0, 0) - 2.52).abs() < 1e-9);
    }

    #[test]
    fn update_models_writes_every_draft_or_none() {
        let (dir, store) = temp_store();
        let (id, _) = store
            .create_provider(
                "atomic",
                "https://example.com/v1",
                ProtocolKind::OpenAiChat,
                None,
                None,
            )
            .unwrap();
        store.add_key(&id, "k1", "sk-1234567890").unwrap();
        store
            .add_models(
                &id,
                vec![
                    AddModelInput {
                        id: "a".into(),
                        display_name: "A".into(),
                        ..AddModelInput::default()
                    },
                    AddModelInput {
                        id: "b".into(),
                        display_name: "B".into(),
                        ..AddModelInput::default()
                    },
                ],
            )
            .unwrap();

        let mut renamed = update("a");
        renamed.display_name = "A renamed".into();
        let mut broken = update("b");
        broken.headers = vec![ModelHeader {
            name: "bad header".into(),
            value: "on".into(),
        }];
        assert!(
            store
                .update_models(&id, vec![renamed.clone(), broken])
                .is_err()
        );
        assert_eq!(store.snapshot().providers[0].models[0].display_name, "A");

        assert!(
            store
                .update_models(&id, vec![update("a"), update("a")])
                .is_err()
        );

        let mut staged = update("b");
        staged.images = true;
        staged.context_window = Some(200_000);
        store.update_models(&id, vec![renamed, staged]).unwrap();
        let reopened = Store::open(dir.path().join("providers.json")).unwrap();
        let models = &reopened.snapshot().providers[0].models;
        assert_eq!(models[0].display_name, "A renamed");
        assert!(models[1].images);
        assert_eq!(models[1].context_window, Some(200_000));
    }

    #[test]
    fn model_test_target_ignores_disabled_flags_but_needs_a_key() {
        let (_dir, store) = temp_store();
        let (id, _) = store
            .create_provider(
                "tested",
                "https://example.com/v1",
                ProtocolKind::OpenAiChat,
                None,
                None,
            )
            .unwrap();
        store
            .add_models(
                &id,
                vec![AddModelInput {
                    id: "m".into(),
                    protocol: Some(ProtocolKind::Anthropic),
                    ..AddModelInput::default()
                }],
            )
            .unwrap();
        assert!(store.resolve_test(&id, "m").is_err());

        store.add_key(&id, "k1", "sk-1234567890").unwrap();
        store.set_provider_enabled(&id, Toggle::Disabled).unwrap();
        store.set_model_enabled(&id, "m", Toggle::Disabled).unwrap();
        let target = store.resolve_test(&id, "m").unwrap();
        assert_eq!(target.protocol, ProtocolKind::Anthropic);
        assert_eq!(target.upstream_model_id, "m");
    }

    #[test]
    fn set_models_enabled_writes_the_whole_group_or_none() {
        let (dir, store) = temp_store();
        let (id, _) = store
            .create_provider(
                "grouped",
                "https://example.com/v1",
                ProtocolKind::OpenAiChat,
                None,
                None,
            )
            .unwrap();
        store.add_key(&id, "k1", "sk-1234567890").unwrap();
        store
            .add_models(
                &id,
                vec![
                    AddModelInput {
                        id: "g1/a".into(),
                        ..AddModelInput::default()
                    },
                    AddModelInput {
                        id: "g1/b".into(),
                        ..AddModelInput::default()
                    },
                ],
            )
            .unwrap();
        let ids = vec!["g1/a".to_owned(), "g1/b".to_owned()];

        store
            .set_models_enabled(&id, &ids, Toggle::Disabled)
            .unwrap();
        assert!(
            store.snapshot().providers[0]
                .models
                .iter()
                .all(|m| !m.enabled)
        );
        let reopened = Store::open(dir.path().join("providers.json")).unwrap();
        assert!(
            reopened.snapshot().providers[0]
                .models
                .iter()
                .all(|m| !m.enabled)
        );

        store
            .set_models_enabled(&id, &ids, Toggle::Enabled)
            .unwrap();
        assert!(
            store.snapshot().providers[0]
                .models
                .iter()
                .all(|m| m.enabled)
        );

        // One unknown id leaves every model as it was.
        let mixed = vec!["g1/a".to_owned(), "missing".to_owned()];
        assert!(
            store
                .set_models_enabled(&id, &mixed, Toggle::Disabled)
                .is_err()
        );
        assert!(
            store.snapshot().providers[0]
                .models
                .iter()
                .all(|m| m.enabled)
        );
    }
}
