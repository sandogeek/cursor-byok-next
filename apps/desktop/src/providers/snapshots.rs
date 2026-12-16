//! Read-only snapshot views and mutation input DTOs for custom providers.

use std::fmt;

use serde::{Deserialize, Serialize};

use super::adapters::{CallIdPolicy, ProtocolKind};

const fn default_true() -> bool {
    true
}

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

/// An image-generation model exposed by a provider (kept isolated from chat models).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProviderImageModelSnapshot {
    pub id: String,
    pub display_name: String,
}

/// Live sync metadata for the special `LocalMagpie` provider.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LocalMagpieStatusSnapshot {
    pub config_dir: String,
    pub cache_dir: String,
    pub gateway_url: String,
    pub synced_at_ms: Option<i64>,
    pub error: Option<String>,
    pub image_models: Vec<ProviderImageModelSnapshot>,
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
    pub call_id_policy: CallIdPolicy,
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
    pub call_id_policy: CallIdPolicy,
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
            call_id_policy: CallIdPolicy::default(),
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
    pub call_id_policy: CallIdPolicy,
    #[serde(default)]
    pub system_prompt: Option<String>,
    #[serde(default)]
    pub headers: Vec<ModelHeader>,
}
