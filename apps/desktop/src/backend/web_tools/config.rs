//! Persistent configuration and redacted UI snapshots for local Web Search /
//! Web Fetch (`~/.cursor-byok-next/web-tools.json`).

use std::{
    fs,
    path::PathBuf,
    sync::{Arc, OnceLock},
};

use nsh_core::prelude::*;
use parking_lot::RwLock;
use serde::{Deserialize, Serialize};

use crate::Result;

pub const DEFAULT_MAX_RESULTS: u32 = 10;
pub const MIN_MAX_RESULTS: u32 = 1;
pub const MAX_MAX_RESULTS: u32 = 25;

/// Whether a Cursor web RPC is handled locally or forwarded to Cursor upstream.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, PropEnum)]
#[serde(rename_all = "kebab-case")]
pub enum WebToolMode {
    #[default]
    #[prop(rename = "local")]
    Local,
    #[prop(rename = "upstream")]
    Upstream,
}

/// Search backend kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, PropEnum)]
#[serde(rename_all = "kebab-case")]
pub enum SearchProviderKind {
    #[prop(rename = "byok-model")]
    ByokModel,
    #[prop(rename = "duckduckgo")]
    Duckduckgo,
    #[prop(rename = "andi")]
    Andi,
    #[prop(rename = "grok")]
    Grok,
    #[prop(rename = "exa")]
    Exa,
    #[prop(rename = "tavily")]
    Tavily,
    #[prop(rename = "brave")]
    Brave,
    #[prop(rename = "jina")]
    Jina,
    #[prop(rename = "firecrawl")]
    Firecrawl,
}

impl SearchProviderKind {
    pub const ALL: [Self; 9] = [
        Self::ByokModel,
        Self::Duckduckgo,
        Self::Andi,
        Self::Grok,
        Self::Exa,
        Self::Tavily,
        Self::Brave,
        Self::Jina,
        Self::Firecrawl,
    ];

    #[must_use]
    pub const fn requires_api_key(self) -> bool {
        matches!(
            self,
            Self::Andi | Self::Exa | Self::Tavily | Self::Brave | Self::Firecrawl
        )
    }

    #[must_use]
    pub const fn supports_api_key(self) -> bool {
        matches!(
            self,
            Self::Andi
                | Self::Grok
                | Self::Exa
                | Self::Tavily
                | Self::Brave
                | Self::Jina
                | Self::Firecrawl
        )
    }
}

/// Protocol used by the Grok search backend.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, PropEnum)]
#[serde(rename_all = "kebab-case")]
pub enum GrokSearchProtocol {
    #[default]
    #[prop(rename = "responses")]
    Responses,
    #[prop(rename = "chat-completions")]
    ChatCompletions,
}

/// Fetch backend kind.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize, PropEnum)]
#[serde(rename_all = "kebab-case")]
pub enum FetchProviderKind {
    #[default]
    #[prop(rename = "builtin")]
    Builtin,
    #[prop(rename = "andi")]
    Andi,
    #[prop(rename = "jina")]
    Jina,
    #[prop(rename = "firecrawl")]
    Firecrawl,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SearchProviderConfig {
    pub kind: SearchProviderKind,
    #[serde(default)]
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub api_key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_url: Option<String>,
    /// For `ByokModel`: `None` follows the current turn's BYOK `model_id`;
    /// `Some("custom:...")` pins a specific BYOK model.
    /// For `Grok`: optional model name override (defaults to `grok-4-1-fast`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_id: Option<String>,
    /// For `ByokModel`: optional reasoning effort override (`"low"`, `"medium"`,
    /// `"high"`, `"xhigh"`, `"max"`); `None` omits reasoning fields.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_effort: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grok_protocol: Option<GrokSearchProtocol>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub grok_x_search: bool,
}

impl SearchProviderConfig {
    fn default_for(kind: SearchProviderKind) -> Self {
        Self {
            kind,
            enabled: kind == SearchProviderKind::Duckduckgo,
            api_key: String::new(),
            base_url: None,
            model_id: None,
            reasoning_effort: None,
            grok_protocol: (kind == SearchProviderKind::Grok)
                .then_some(GrokSearchProtocol::Responses),
            grok_x_search: false,
        }
    }

    pub(crate) fn is_runnable(&self) -> bool {
        if !self.enabled {
            return false;
        }
        if self.kind.requires_api_key() && self.api_key.trim().is_empty() {
            return false;
        }
        if self.kind == SearchProviderKind::Grok
            && self.base_url.is_none()
            && self.api_key.trim().is_empty()
        {
            return false;
        }
        true
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WebSearchConfig {
    #[serde(default)]
    pub mode: WebToolMode,
    #[serde(default = "default_search_providers")]
    pub providers: Vec<SearchProviderConfig>,
    #[serde(default)]
    pub parallel: bool,
    #[serde(default = "default_max_results")]
    pub max_results: u32,
}

impl Default for WebSearchConfig {
    fn default() -> Self {
        Self {
            mode: WebToolMode::Local,
            providers: default_search_providers(),
            parallel: false,
            max_results: DEFAULT_MAX_RESULTS,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WebFetchConfig {
    #[serde(default)]
    pub mode: WebToolMode,
    #[serde(default)]
    pub provider: FetchProviderKind,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub andi_api_key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub andi_base_url: Option<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub jina_api_key: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub firecrawl_api_key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub firecrawl_base_url: Option<String>,
}

impl Default for WebFetchConfig {
    fn default() -> Self {
        Self {
            mode: WebToolMode::Local,
            provider: FetchProviderKind::Builtin,
            andi_api_key: String::new(),
            andi_base_url: None,
            jina_api_key: String::new(),
            firecrawl_api_key: String::new(),
            firecrawl_base_url: None,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WebToolsConfig {
    #[serde(default)]
    pub search: WebSearchConfig,
    #[serde(default)]
    pub fetch: WebFetchConfig,
}

/// Redacted view of one search provider mirrored to TSX.
#[derive(Clone, Debug, PartialEq, Eq, JsObject)]
pub struct SearchProviderView {
    pub kind: SearchProviderKind,
    pub enabled: bool,
    pub has_api_key: bool,
    pub masked_api_key: String,
    pub base_url: Option<String>,
    pub model_id: Option<String>,
    pub reasoning_effort: Option<String>,
    pub grok_protocol: Option<GrokSearchProtocol>,
    pub grok_x_search: bool,
}

/// Full redacted Web Tools settings mirrored to TSX.
#[derive(Clone, Debug, PartialEq, Eq, JsObject)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "JsObject DTO exposes independent redacted fetch-key flags to TSX"
)]
pub struct WebToolsState {
    pub search_mode: WebToolMode,
    pub search_providers: Vec<SearchProviderView>,
    pub search_parallel: bool,
    pub search_max_results: u32,
    pub fetch_mode: WebToolMode,
    pub fetch_provider: FetchProviderKind,
    pub fetch_andi_has_key: bool,
    pub fetch_andi_masked_key: String,
    pub fetch_andi_base_url: Option<String>,
    pub fetch_jina_has_key: bool,
    pub fetch_jina_masked_key: String,
    pub fetch_firecrawl_has_key: bool,
    pub fetch_firecrawl_masked_key: String,
    pub fetch_firecrawl_base_url: Option<String>,
}

/// Input patch for updating one search provider from TSX.
#[derive(Clone, Debug, PartialEq, Eq, JsObject)]
pub struct SearchProviderPatch {
    pub kind: SearchProviderKind,
    pub enabled: bool,
    /// `None` preserves the saved key; `Some("")` clears it; `Some(k)` replaces it.
    pub api_key: Option<String>,
    pub base_url: Option<String>,
    pub model_id: Option<String>,
    pub reasoning_effort: Option<String>,
    pub grok_protocol: Option<GrokSearchProtocol>,
    pub grok_x_search: Option<bool>,
}

/// Input patch for updating Web Tools settings from TSX.
#[derive(Clone, Debug, PartialEq, Eq, JsObject)]
pub struct WebToolsPatch {
    pub search_mode: WebToolMode,
    pub search_providers: Vec<SearchProviderPatch>,
    pub search_parallel: bool,
    pub search_max_results: u32,
    pub fetch_mode: WebToolMode,
    pub fetch_provider: FetchProviderKind,
    /// `None` preserves the saved key; `Some("")` clears it.
    pub fetch_andi_api_key: Option<String>,
    pub fetch_andi_base_url: Option<String>,
    /// `None` preserves the saved key; `Some("")` clears it.
    pub fetch_jina_api_key: Option<String>,
    /// `None` preserves the saved key; `Some("")` clears it.
    pub fetch_firecrawl_api_key: Option<String>,
    pub fetch_firecrawl_base_url: Option<String>,
}

/// Persistent store for Web Search & Web Fetch settings.
#[derive(Debug)]
pub struct WebToolsSettings {
    path: PathBuf,
    state: RwLock<WebToolsConfig>,
}

impl WebToolsSettings {
    /// Opens `~/.cursor-byok-next/web-tools.json`.
    pub fn managed() -> Result<Self> {
        Ok(Self::at(crate::storage::data_dir()?.join("web-tools.json")))
    }

    /// Opens an explicit settings file (for tests). Missing or malformed files
    /// degrade to defaults.
    #[must_use]
    pub fn at(path: PathBuf) -> Self {
        let loaded = match fs::read_to_string(&path) {
            Ok(data) => match serde_json::from_str::<WebToolsConfig>(&data) {
                Ok(config) => config,
                Err(error) => {
                    tracing::warn!(
                        %error,
                        path = %path.display(),
                        "web-tools.json is not valid JSON; using default web tools configuration"
                    );
                    WebToolsConfig::default()
                }
            },
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => WebToolsConfig::default(),
            Err(error) => {
                tracing::warn!(
                    %error,
                    path = %path.display(),
                    "cannot read web-tools.json; using default web tools configuration"
                );
                WebToolsConfig::default()
            }
        };
        Self {
            path,
            state: RwLock::new(normalize_config(loaded)),
        }
    }

    pub(crate) fn config(&self) -> WebToolsConfig {
        self.state.read().clone()
    }

    #[must_use]
    pub fn snapshot(&self) -> WebToolsState {
        view_from_config(&self.state.read())
    }

    /// Replaces Web Tools settings atomically, preserving secrets left as `None`.
    pub fn update(&self, patch: &WebToolsPatch) -> Result<WebToolsState> {
        let mut next = self.state.read().clone();
        next.search.mode = patch.search_mode;
        next.search.parallel = patch.search_parallel;
        next.search.max_results = clamp_max_results(patch.search_max_results);

        let mut providers = Vec::with_capacity(SearchProviderKind::ALL.len());
        for kind in SearchProviderKind::ALL {
            let existing = next
                .search
                .providers
                .iter()
                .find(|item| item.kind == kind)
                .cloned()
                .unwrap_or_else(|| SearchProviderConfig::default_for(kind));
            if let Some(entry) = patch.search_providers.iter().find(|item| item.kind == kind) {
                let api_key = if kind.supports_api_key() {
                    apply_secret_patch(&existing.api_key, entry.api_key.as_deref())
                } else {
                    String::new()
                };
                let (grok_protocol, grok_x_search) = if kind == SearchProviderKind::Grok {
                    (
                        Some(
                            entry
                                .grok_protocol
                                .or(existing.grok_protocol)
                                .unwrap_or_default(),
                        ),
                        entry.grok_x_search.unwrap_or(existing.grok_x_search),
                    )
                } else {
                    (None, false)
                };
                providers.push(SearchProviderConfig {
                    kind,
                    enabled: entry.enabled,
                    api_key,
                    base_url: normalize_optional(entry.base_url.as_deref()),
                    model_id: normalize_optional(entry.model_id.as_deref()),
                    reasoning_effort: if kind == SearchProviderKind::ByokModel {
                        crate::backend::catalog::normalize_optional_effort(
                            entry.reasoning_effort.clone(),
                        )
                    } else {
                        None
                    },
                    grok_protocol,
                    grok_x_search,
                });
            } else {
                providers.push(existing);
            }
        }
        next.search.providers = providers;

        next.fetch.mode = patch.fetch_mode;
        next.fetch.provider = patch.fetch_provider;
        next.fetch.andi_api_key = apply_secret_patch(
            &next.fetch.andi_api_key,
            patch.fetch_andi_api_key.as_deref(),
        );
        next.fetch.andi_base_url = normalize_optional(patch.fetch_andi_base_url.as_deref());
        next.fetch.jina_api_key = apply_secret_patch(
            &next.fetch.jina_api_key,
            patch.fetch_jina_api_key.as_deref(),
        );
        next.fetch.firecrawl_api_key = apply_secret_patch(
            &next.fetch.firecrawl_api_key,
            patch.fetch_firecrawl_api_key.as_deref(),
        );
        next.fetch.firecrawl_base_url =
            normalize_optional(patch.fetch_firecrawl_base_url.as_deref());

        let normalized = normalize_config(next);
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut data = serde_json::to_vec_pretty(&normalized)?;
        data.push(b'\n');
        crate::storage::write(&self.path, &data)?;
        let snapshot = view_from_config(&normalized);
        *self.state.write() = normalized;
        Ok(snapshot)
    }

    pub(crate) fn export_config(&self, secrets: SecretMode) -> WebToolsConfig {
        let mut config = self.state.read().clone();
        if secrets == SecretMode::Redact {
            for provider in &mut config.search.providers {
                provider.api_key.clear();
            }
            config.fetch.andi_api_key.clear();
            config.fetch.jina_api_key.clear();
            config.fetch.firecrawl_api_key.clear();
        }
        config
    }

    pub(crate) fn snapshot_for_rollback(&self) -> Result<WebToolsRollbackSnapshot> {
        let state = self.state.read().clone();
        let disk_bytes = match fs::read(&self.path) {
            Ok(data) => Some(data),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => return Err(error.into()),
        };
        Ok(WebToolsRollbackSnapshot { state, disk_bytes })
    }

    pub(crate) fn restore_rollback(&self, snapshot: WebToolsRollbackSnapshot) -> Result<()> {
        match snapshot.disk_bytes.as_deref() {
            Some(data) => {
                if let Some(parent) = self.path.parent()
                    && !parent.as_os_str().is_empty()
                {
                    fs::create_dir_all(parent)?;
                }
                crate::storage::write_with_mode(&self.path, data, 0o600)?;
            }
            None => match fs::remove_file(&self.path) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(error.into()),
            },
        }
        *self.state.write() = snapshot.state;
        Ok(())
    }

    pub(crate) fn replace_config(
        &self,
        incoming: WebToolsConfig,
        secrets: SecretRestoreMode,
    ) -> Result<WebToolsState> {
        let existing = self.state.read().clone();
        let mut next = normalize_config(incoming);
        if secrets == SecretRestoreMode::PreserveExisting {
            for provider in &mut next.search.providers {
                if provider.kind.supports_api_key()
                    && provider.api_key.is_empty()
                    && let Some(prev) = existing
                        .search
                        .providers
                        .iter()
                        .find(|item| item.kind == provider.kind)
                {
                    provider.api_key.clone_from(&prev.api_key);
                }
            }
            if next.fetch.andi_api_key.is_empty() {
                next.fetch
                    .andi_api_key
                    .clone_from(&existing.fetch.andi_api_key);
            }
            if next.fetch.jina_api_key.is_empty() {
                next.fetch
                    .jina_api_key
                    .clone_from(&existing.fetch.jina_api_key);
            }
            if next.fetch.firecrawl_api_key.is_empty() {
                next.fetch
                    .firecrawl_api_key
                    .clone_from(&existing.fetch.firecrawl_api_key);
            }
        }
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut data = serde_json::to_vec_pretty(&next)?;
        data.push(b'\n');
        crate::storage::write_with_mode(&self.path, &data, 0o600)?;
        let snapshot = view_from_config(&next);
        *self.state.write() = next;
        Ok(snapshot)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SecretMode {
    Include,
    Redact,
}

/// Raw pre-import web-tools state used to roll back a partially failed backup import.
pub(crate) struct WebToolsRollbackSnapshot {
    state: WebToolsConfig,
    disk_bytes: Option<Vec<u8>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SecretRestoreMode {
    Overwrite,
    PreserveExisting,
}

static SHARED: OnceLock<Arc<WebToolsSettings>> = OnceLock::new();

/// Process-wide Web Tools settings shared between the HTTP backend and TSX.
pub fn shared_settings() -> Result<Arc<WebToolsSettings>> {
    if let Some(settings) = SHARED.get() {
        return Ok(Arc::clone(settings));
    }
    let settings = Arc::new(WebToolsSettings::managed()?);
    Ok(Arc::clone(SHARED.get_or_init(|| settings)))
}

fn default_search_providers() -> Vec<SearchProviderConfig> {
    SearchProviderKind::ALL
        .into_iter()
        .map(SearchProviderConfig::default_for)
        .collect()
}

const fn default_max_results() -> u32 {
    DEFAULT_MAX_RESULTS
}

fn clamp_max_results(value: u32) -> u32 {
    value.clamp(MIN_MAX_RESULTS, MAX_MAX_RESULTS)
}

fn normalize_optional(value: Option<&str>) -> Option<String> {
    value
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(ToOwned::to_owned)
}

fn apply_secret_patch(existing: &str, patch: Option<&str>) -> String {
    match patch {
        None => existing.to_owned(),
        Some(value) => value.trim().to_owned(),
    }
}

fn normalize_config(mut config: WebToolsConfig) -> WebToolsConfig {
    let mut normalized_providers = Vec::with_capacity(SearchProviderKind::ALL.len());
    for kind in SearchProviderKind::ALL {
        let found = config
            .search
            .providers
            .iter()
            .find(|item| item.kind == kind)
            .cloned()
            .unwrap_or_else(|| SearchProviderConfig::default_for(kind));
        let (grok_protocol, grok_x_search) = if kind == SearchProviderKind::Grok {
            (
                Some(found.grok_protocol.unwrap_or_default()),
                found.grok_x_search,
            )
        } else {
            (None, false)
        };
        normalized_providers.push(SearchProviderConfig {
            kind,
            enabled: found.enabled,
            api_key: if kind.supports_api_key() {
                found.api_key.trim().to_owned()
            } else {
                String::new()
            },
            base_url: normalize_optional(found.base_url.as_deref()),
            model_id: normalize_optional(found.model_id.as_deref()),
            reasoning_effort: if kind == SearchProviderKind::ByokModel {
                crate::backend::catalog::normalize_optional_effort(found.reasoning_effort)
            } else {
                None
            },
            grok_protocol,
            grok_x_search,
        });
    }
    config.search.providers = normalized_providers;
    config.search.max_results = clamp_max_results(config.search.max_results);
    config.fetch.andi_api_key = config.fetch.andi_api_key.trim().to_owned();
    config.fetch.andi_base_url = normalize_optional(config.fetch.andi_base_url.as_deref());
    config.fetch.jina_api_key = config.fetch.jina_api_key.trim().to_owned();
    config.fetch.firecrawl_api_key = config.fetch.firecrawl_api_key.trim().to_owned();
    config.fetch.firecrawl_base_url =
        normalize_optional(config.fetch.firecrawl_base_url.as_deref());
    config
}

fn mask_secret(secret: &str) -> String {
    let trimmed = secret.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let char_count = trimmed.chars().count();
    if char_count <= 8 {
        return "****".to_owned();
    }
    let prefix: String = trimmed.chars().take(4).collect();
    let suffix: String = trimmed.chars().skip(char_count - 4).collect();
    format!("{prefix}...{suffix}")
}

fn view_from_config(config: &WebToolsConfig) -> WebToolsState {
    WebToolsState {
        search_mode: config.search.mode,
        search_providers: config
            .search
            .providers
            .iter()
            .map(|entry| SearchProviderView {
                kind: entry.kind,
                enabled: entry.enabled,
                has_api_key: !entry.api_key.is_empty(),
                masked_api_key: mask_secret(&entry.api_key),
                base_url: entry.base_url.clone(),
                model_id: entry.model_id.clone(),
                reasoning_effort: entry.reasoning_effort.clone(),
                grok_protocol: entry.grok_protocol,
                grok_x_search: entry.grok_x_search,
            })
            .collect(),
        search_parallel: config.search.parallel,
        search_max_results: config.search.max_results,
        fetch_mode: config.fetch.mode,
        fetch_provider: config.fetch.provider,
        fetch_andi_has_key: !config.fetch.andi_api_key.is_empty(),
        fetch_andi_masked_key: mask_secret(&config.fetch.andi_api_key),
        fetch_andi_base_url: config.fetch.andi_base_url.clone(),
        fetch_jina_has_key: !config.fetch.jina_api_key.is_empty(),
        fetch_jina_masked_key: mask_secret(&config.fetch.jina_api_key),
        fetch_firecrawl_has_key: !config.fetch.firecrawl_api_key.is_empty(),
        fetch_firecrawl_masked_key: mask_secret(&config.fetch.firecrawl_api_key),
        fetch_firecrawl_base_url: config.fetch.firecrawl_base_url.clone(),
    }
}
