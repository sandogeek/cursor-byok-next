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

fn parse_custom_model_id(value: &str) -> Option<CustomModelId<'_>> {
    let rest = value.strip_prefix(CUSTOM_MODEL_ID_PREFIX)?;
    let (provider, model) = rest.split_once('/')?;
    (!provider.is_empty() && !model.is_empty()).then_some(CustomModelId { provider, model })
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
    base_url: String,
    #[serde(default)]
    protocol: ProtocolKind,
    #[serde(default = "default_true")]
    enabled: bool,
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
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProviderModelSnapshot {
    pub id: String,
    pub display_name: String,
    pub protocol: Option<ProtocolKind>,
    pub images: bool,
    pub max_output_tokens: Option<u64>,
    pub enabled: bool,
}

/// Redacted custom provider view safe for UI rendering.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CustomProviderSnapshot {
    pub id: String,
    pub name: String,
    pub base_url: String,
    pub host: String,
    pub protocol: ProtocolKind,
    pub enabled: bool,
    pub keys: Vec<ProviderKeySnapshot>,
    pub models: Vec<ProviderModelSnapshot>,
}

/// Full redacted provider list snapshot.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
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
}

/// Input payload for updating a model's configuration.
#[derive(Clone, Debug)]
pub struct UpdateModelInput {
    pub model_id: String,
    pub display_name: String,
    pub protocol: Option<ProtocolKind>,
    pub images: bool,
    pub max_output_tokens: Option<u64>,
}

/// Resolved target for an upstream inference call.
pub(super) struct ResolvedCallTarget {
    pub base_url: String,
    pub protocol: ProtocolKind,
    pub upstream_model_id: String,
    pub max_output_tokens: Option<u64>,
    pub secret: String,
}

impl fmt::Debug for ResolvedCallTarget {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ResolvedCallTarget")
            .field("base_url", &self.base_url)
            .field("protocol", &self.protocol)
            .field("upstream_model_id", &self.upstream_model_id)
            .field("max_output_tokens", &self.max_output_tokens)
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
        Self::open(dir.join(STORE_FILENAME))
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
            if !provider.enabled || !provider.keys.iter().any(|key| key.enabled) {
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
            .find(|item| item.id == parsed.provider)?;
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
            secret: key.secret.clone(),
        })
    }

    pub(super) fn resolve_fetch(&self, provider_id: &str) -> Result<ResolvedFetchTarget> {
        let guard = self.file.read();
        let provider = guard
            .providers
            .iter()
            .find(|item| item.id == provider_id)
            .ok_or_else(|| Error::NotFound(format!("custom provider '{provider_id}' not found")))?;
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
            base_url,
            protocol,
            enabled: true,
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
            let before = file.providers.len();
            file.providers.retain(|item| item.id != provider_id);
            if file.providers.len() == before {
                return Err(Error::NotFound(format!(
                    "custom provider '{provider_id}' not found"
                )));
            }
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
            let display_name = item.display_name.trim().to_owned();
            normalized.push(CustomModelRecord {
                id,
                display_name,
                protocol: item.protocol,
                images: item.images,
                max_output_tokens: item.max_output_tokens.filter(|tokens| *tokens > 0),
                enabled: true,
            });
        }
        self.mutate(|file| {
            let provider = find_provider_mut(file, provider_id)?;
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

    pub(super) fn update_model(
        &self,
        provider_id: &str,
        input: &UpdateModelInput,
    ) -> Result<ProvidersSnapshotData> {
        let display_name = input.display_name.trim().to_owned();
        let max_output_tokens = input.max_output_tokens.filter(|tokens| *tokens > 0);
        self.mutate(|file| {
            let provider = find_provider_mut(file, provider_id)?;
            let model = find_model_mut(provider, &input.model_id)?;
            model.display_name = display_name;
            model.protocol = input.protocol;
            model.images = input.images;
            model.max_output_tokens = max_output_tokens;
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
            let model = find_model_mut(provider, model_id)?;
            model.enabled = state.is_enabled();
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
    let file: ProvidersFile = serde_json::from_str(&raw).map_err(|error| {
        Error::Storage(format!(
            "cannot parse custom providers file {}: {error}",
            path.display()
        ))
    })?;
    Ok(file)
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
                enabled: model.enabled,
            })
            .collect(),
    }
}

fn catalog_model(provider: &CustomProviderRecord, model: &CustomModelRecord) -> CatalogModel {
    let label = if model.display_name.trim().is_empty() {
        model.id.as_str()
    } else {
        model.display_name.trim()
    };
    CatalogModel {
        id: custom_model_id(&provider.id, &model.id),
        model_id: model.id.clone(),
        display_name: format!("{label} · {}", provider.name),
        description: Some(format!(
            "{} ({})",
            provider.name,
            host_label(&provider.base_url)
        )),
        provider_type: provider.name.clone(),
        max_output_tokens: model.max_output_tokens,
        images: model.images,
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
        assert_eq!(catalog[0].display_name, "GPT-5 · aihub-openai");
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
                }],
            )
            .unwrap();
        assert!(store.configured_models().is_empty());
        assert!(
            store
                .resolve_call(&custom_model_id(&id, "claude-sonnet-4-5"))
                .is_err()
        );

        let snap = store.add_key(&id, "k1", "sk-ant-1234567890").unwrap();
        assert_eq!(store.configured_models().len(), 1);
        assert_eq!(snap.providers[0].keys.len(), 1);

        store.set_provider_enabled(&id, Toggle::Disabled).unwrap();
        assert!(store.configured_models().is_empty());
    }
}
