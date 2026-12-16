//! Persistent configuration and redacted UI snapshots for local Image
//! Generation (`~/.cursor-byok-next/image-gen.json`).

use std::{
    fs,
    path::PathBuf,
    sync::{Arc, OnceLock},
};

use nsh_core::prelude::*;
use parking_lot::RwLock;
use serde::{Deserialize, Serialize};

use crate::Result;

/// Whether `/aiserver.v1.AiService/RunGenerateImage` is handled locally or
/// forwarded upstream to Cursor.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, PropEnum)]
#[serde(rename_all = "kebab-case")]
pub enum ImageGenMode {
    #[default]
    #[prop(rename = "upstream")]
    Upstream,
    #[prop(rename = "local")]
    Local,
}

/// Upstream image generation protocol spoken by the local handler.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, PropEnum)]
#[serde(rename_all = "kebab-case")]
pub enum ImageGenProtocol {
    #[default]
    #[prop(rename = "openai-images")]
    OpenAiImages,
    #[prop(rename = "gemini")]
    Gemini,
}

/// Where local image generation gets its base URL and API key.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, PropEnum)]
#[serde(rename_all = "kebab-case")]
pub enum ImageGenCredentialSource {
    #[default]
    #[prop(rename = "provider")]
    Provider,
    #[prop(rename = "custom")]
    Custom,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ImageGenConfig {
    #[serde(default)]
    pub mode: ImageGenMode,
    #[serde(default)]
    pub protocol: ImageGenProtocol,
    #[serde(default)]
    pub credential_source: ImageGenCredentialSource,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_url: Option<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub api_key: String,
}

/// Redacted Image Generation settings mirrored to TSX.
#[derive(Clone, Debug, PartialEq, Eq, JsObject)]
pub struct ImageGenState {
    pub mode: ImageGenMode,
    pub protocol: ImageGenProtocol,
    pub credential_source: ImageGenCredentialSource,
    pub provider_id: Option<String>,
    pub model: Option<String>,
    pub base_url: Option<String>,
    pub has_api_key: bool,
    pub masked_api_key: String,
}

/// Input patch for updating Image Generation settings from TSX.
#[derive(Clone, Debug, PartialEq, Eq, JsObject)]
pub struct ImageGenPatch {
    pub mode: ImageGenMode,
    pub protocol: ImageGenProtocol,
    pub credential_source: ImageGenCredentialSource,
    pub provider_id: Option<String>,
    pub model: Option<String>,
    pub base_url: Option<String>,
    /// `None` preserves the saved key; `Some("")` clears it; `Some(k)` replaces it.
    pub api_key: Option<String>,
}

/// Persistent store for Image Generation settings.
#[derive(Debug)]
pub struct ImageGenSettings {
    path: PathBuf,
    state: RwLock<ImageGenConfig>,
}

impl ImageGenSettings {
    /// Opens `~/.cursor-byok-next/image-gen.json`.
    pub fn managed() -> Result<Self> {
        Ok(Self::at(crate::storage::data_dir()?.join("image-gen.json")))
    }

    /// Opens an explicit settings file (for tests). Missing or malformed files
    /// degrade to defaults.
    #[must_use]
    pub fn at(path: PathBuf) -> Self {
        let loaded = match fs::read_to_string(&path) {
            Ok(data) => match serde_json::from_str::<ImageGenConfig>(&data) {
                Ok(config) => config,
                Err(error) => {
                    tracing::warn!(
                        %error,
                        path = %path.display(),
                        "image-gen.json is not valid JSON; using default image generation configuration"
                    );
                    ImageGenConfig::default()
                }
            },
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => ImageGenConfig::default(),
            Err(error) => {
                tracing::warn!(
                    %error,
                    path = %path.display(),
                    "cannot read image-gen.json; using default image generation configuration"
                );
                ImageGenConfig::default()
            }
        };
        Self {
            path,
            state: RwLock::new(normalize_config(loaded)),
        }
    }

    pub(crate) fn config(&self) -> ImageGenConfig {
        self.state.read().clone()
    }

    /// Returns a redacted snapshot suitable for TSX rendering.
    #[must_use]
    pub fn snapshot(&self) -> ImageGenState {
        view_from_config(&self.state.read())
    }

    /// Replaces Image Generation settings atomically, preserving `api_key` when `None`.
    pub fn update(&self, patch: &ImageGenPatch) -> Result<ImageGenState> {
        let current = self.state.read().clone();
        let next = normalize_config(ImageGenConfig {
            mode: patch.mode,
            protocol: patch.protocol,
            credential_source: patch.credential_source,
            provider_id: patch.provider_id.clone(),
            model: patch.model.clone(),
            base_url: patch.base_url.clone(),
            api_key: apply_secret_patch(&current.api_key, patch.api_key.as_deref()),
        });
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut data = serde_json::to_vec_pretty(&next)?;
        data.push(b'\n');
        crate::storage::write(&self.path, &data)?;
        let snapshot = view_from_config(&next);
        *self.state.write() = next;
        Ok(snapshot)
    }

    pub(crate) fn export_config(&self, include_secrets: SecretMode) -> ImageGenConfig {
        let mut config = self.state.read().clone();
        if include_secrets == SecretMode::Redact {
            config.api_key.clear();
        }
        config
    }

    pub(crate) fn replace_config(
        &self,
        incoming: ImageGenConfig,
        secrets: SecretRestoreMode,
    ) -> Result<ImageGenState> {
        let existing = self.state.read().clone();
        let mut next = normalize_config(incoming);
        if secrets == SecretRestoreMode::PreserveExisting && next.api_key.is_empty() {
            next.api_key.clone_from(&existing.api_key);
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SecretRestoreMode {
    Overwrite,
    PreserveExisting,
}

static SHARED: OnceLock<Arc<ImageGenSettings>> = OnceLock::new();

/// Process-wide Image Generation settings shared between the HTTP backend and TSX.
pub fn shared_settings() -> Result<Arc<ImageGenSettings>> {
    if let Some(settings) = SHARED.get() {
        return Ok(Arc::clone(settings));
    }
    let settings = Arc::new(ImageGenSettings::managed()?);
    Ok(Arc::clone(SHARED.get_or_init(|| settings)))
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

fn normalize_config(mut config: ImageGenConfig) -> ImageGenConfig {
    config.provider_id = normalize_optional(config.provider_id.as_deref());
    config.model = normalize_optional(config.model.as_deref());
    config.base_url = normalize_optional(config.base_url.as_deref());
    config.api_key = config.api_key.trim().to_owned();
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

fn view_from_config(config: &ImageGenConfig) -> ImageGenState {
    ImageGenState {
        mode: config.mode,
        protocol: config.protocol,
        credential_source: config.credential_source,
        provider_id: config.provider_id.clone(),
        model: config.model.clone(),
        base_url: config.base_url.clone(),
        has_api_key: !config.api_key.is_empty(),
        masked_api_key: mask_secret(&config.api_key),
    }
}
