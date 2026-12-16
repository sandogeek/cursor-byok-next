//! Portable configuration backup export, inspection, and import.
//!
//! Backups capture every user-configured portable setting (`providers.json`,
//! `catalog.json`, `web-tools.json`, `image-gen.json`, `grok_cli.json`,
//! `harness.json`'s `preferredPort`, `desktop.json`, and TSX UI preferences)
//! while explicitly excluding machine-bound state (local CA keys, active
//! takeover/proxy runtime state, `daemon-patch/` backups, `cli/bin/` scripts,
//! call logs, rule mirrors, font caches, and OS login items).

mod crypto;

use std::{fs, path::Path, sync::Arc};

use chrono::Utc;
use nsh_core::{
    element::{JsObject, PropEnum, pick_paths, pick_save_path},
    file_dialog::{FileFilter, OpenDialog, SaveDialog},
};
use serde::{Deserialize, Serialize};

use self::crypto::{
    DecryptError, EncryptedPayload, EnvelopeSecrets, decrypt_payload, encrypt_payload, envelope_aad,
};
use crate::{
    Error, Result,
    backend::{
        catalog::{CatalogSettings, CatalogState},
        image_gen::{
            ImageGenSettings,
            config::{
                ImageGenConfig, SecretMode as ImageGenSecretMode,
                SecretRestoreMode as ImageGenSecretRestoreMode,
            },
        },
        web_tools::{
            WebToolsSettings,
            config::{
                SecretMode as WebToolsSecretMode, SecretRestoreMode as WebToolsSecretRestoreMode,
                WebToolsConfig,
            },
        },
    },
    desktop::{AppAppearance, DockIcon},
    fonts::InterfaceFont,
    harness::{GrokCliSettings, PortChoice},
    providers::{
        CustomProviderRecord, ProviderImportMode, ProviderImportStats, ProviderStore, SecretPolicy,
        summarize_backup_providers,
    },
};

pub const BACKUP_FORMAT: &str = "cursor-byok-next-backup";
pub const BACKUP_VERSION: u32 = 1;
const MAX_BACKUP_FILE_BYTES: u64 = 16 * 1024 * 1024;

/// Which sections of a backup to restore during import.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PropEnum)]
pub enum BackupImportScope {
    /// Restore providers and all other portable settings present in the backup.
    #[default]
    #[prop(rename = "all")]
    All,
    /// Restore only custom providers (and Local Magpie config) without altering
    /// any other app settings.
    #[prop(rename = "providers-only")]
    ProvidersOnly,
}

/// How incoming custom providers interact with existing local providers.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PropEnum)]
pub enum BackupImportMode {
    /// Keep existing local custom providers not in the backup; add or update
    /// matching IDs from the backup.
    #[default]
    #[prop(rename = "merge")]
    Merge,
    /// Replace the local provider list with the backup's providers.
    #[prop(rename = "replace")]
    Replace,
}

impl From<BackupImportMode> for ProviderImportMode {
    fn from(value: BackupImportMode) -> Self {
        match value {
            BackupImportMode::Merge => Self::Merge,
            BackupImportMode::Replace => Self::Replace,
        }
    }
}

/// Outcome of inspecting a backup file before import.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PropEnum)]
pub enum BackupInspectStatus {
    /// Envelope decoded and validated; `preview` is populated.
    #[prop(rename = "ready")]
    Ready,
    /// Envelope is encrypted and no password has been supplied yet.
    #[prop(rename = "needs-password")]
    NeedsPassword,
    /// Envelope is encrypted and the supplied password failed decryption.
    #[prop(rename = "wrong-password")]
    WrongPassword,
}

/// Configuration sections present inside a backup payload.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PropEnum)]
pub enum BackupSection {
    #[prop(rename = "providers")]
    Providers,
    #[prop(rename = "local-magpie")]
    LocalMagpie,
    #[prop(rename = "catalog")]
    Catalog,
    #[prop(rename = "web-tools")]
    WebTools,
    #[prop(rename = "image-gen")]
    ImageGen,
    #[prop(rename = "grok-cli")]
    GrokCli,
    #[prop(rename = "preferred-port")]
    PreferredPort,
    #[prop(rename = "desktop")]
    Desktop,
    #[prop(rename = "ui")]
    Ui,
}

/// Desktop shell settings carried in a backup.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsObject)]
#[serde(rename_all = "camelCase")]
pub struct BackupDesktopPreferences {
    #[serde(default = "default_true")]
    pub show_dock_icon: bool,
    #[serde(default)]
    pub silent_start: bool,
    #[serde(default)]
    pub interface_font: InterfaceFont,
}

impl Default for BackupDesktopPreferences {
    fn default() -> Self {
        Self {
            show_dock_icon: DockIcon::default().is_visible(),
            silent_start: false,
            interface_font: InterfaceFont::default(),
        }
    }
}

/// TSX-owned UI preferences carried in a backup.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsObject)]
#[serde(rename_all = "camelCase")]
pub struct BackupUiPreferences {
    #[serde(default)]
    pub appearance: AppAppearance,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub locale: Option<String>,
    #[serde(default = "default_true")]
    pub auto_update_check: bool,
}

impl Default for BackupUiPreferences {
    fn default() -> Self {
        Self {
            appearance: AppAppearance::default(),
            locale: None,
            auto_update_check: true,
        }
    }
}

impl BackupUiPreferences {
    fn normalize(mut self) -> Self {
        self.locale = self
            .locale
            .map(|tag| tag.trim().to_owned())
            .filter(|tag| !tag.is_empty());
        self
    }
}

/// Non-secret client state passed from TSX at export time so `Harness`,
/// `Desktop`, and `Storage` remain the sole owners of their state.
#[derive(Debug, Clone, PartialEq, Eq, JsObject)]
pub struct BackupClientState {
    pub preferred_proxy_port: Option<u16>,
    pub grok_cli: GrokCliSettings,
    pub desktop: BackupDesktopPreferences,
    pub ui: BackupUiPreferences,
}

/// Wrapper preserving the distinction between "harness section absent" and
/// "harness section present with `preferredProxyPort: null` (Unset)".
#[derive(Debug, Clone, Copy, PartialEq, Eq, JsObject)]
pub struct BackupPortPreference {
    pub preferred_proxy_port: Option<u16>,
}

/// Non-secret sections returned after a successful import for TSX to apply
/// through `Harness`, `Desktop`, and `Storage`.
#[derive(Debug, Clone, Default, PartialEq, Eq, JsObject)]
pub struct BackupImportedClientState {
    pub harness: Option<BackupPortPreference>,
    pub grok_cli: Option<GrokCliSettings>,
    pub desktop: Option<BackupDesktopPreferences>,
    pub ui: Option<BackupUiPreferences>,
}

/// Export options passed across the native boundary.
#[derive(Debug, Clone, PartialEq, Eq, JsObject)]
pub struct BackupExportRequest {
    pub path: String,
    pub include_secrets: bool,
    pub password: Option<String>,
    pub app_version: String,
    pub client_state: BackupClientState,
}

/// Summary returned after writing a backup file.
#[derive(Debug, Clone, PartialEq, Eq, JsObject)]
pub struct BackupExportResult {
    pub path: String,
    pub file_name: String,
    pub encrypted: bool,
    pub includes_secrets: bool,
    pub custom_provider_count: u32,
    pub model_count: u32,
    pub key_count: u32,
}

/// Decoded backup summary shown to the user before confirming import.
#[derive(Debug, Clone, PartialEq, Eq, JsObject)]
pub struct BackupPreview {
    pub custom_provider_count: u32,
    pub model_count: u32,
    pub key_count: u32,
    pub sections: Vec<BackupSection>,
}

/// Result of reading and optionally decrypting a backup file for preview.
#[derive(Debug, Clone, PartialEq, Eq, JsObject)]
pub struct BackupInspectResult {
    pub status: BackupInspectStatus,
    pub file_name: String,
    pub format_version: u32,
    pub exported_at: String,
    pub app_version: String,
    pub encrypted: bool,
    pub includes_secrets: bool,
    pub preview: Option<BackupPreview>,
}

/// Import request passed across the native boundary.
#[derive(Debug, Clone, PartialEq, Eq, JsObject)]
pub struct BackupImportRequest {
    pub path: String,
    pub scope: BackupImportScope,
    pub mode: BackupImportMode,
    pub password: Option<String>,
}

/// Result returned after importing a backup.
#[derive(Debug, Clone, PartialEq, Eq, JsObject)]
pub struct BackupImportResult {
    pub scope: BackupImportScope,
    pub mode: BackupImportMode,
    pub includes_secrets: bool,
    pub custom_provider_count: u32,
    pub added_providers: u32,
    pub updated_providers: u32,
    pub preserved_providers: u32,
    pub model_count: u32,
    pub imported_client_state: BackupImportedClientState,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct BackupHarnessSection {
    #[serde(default)]
    preferred_port: PortChoice,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct BackupPayload {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    providers: Option<Vec<CustomProviderRecord>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    catalog: Option<CatalogState>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    web_tools: Option<WebToolsConfig>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    image_gen: Option<ImageGenConfig>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    grok_cli: Option<GrokCliSettings>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    harness: Option<BackupHarnessSection>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    desktop: Option<BackupDesktopPreferences>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    ui: Option<BackupUiPreferences>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct BackupEnvelope {
    format: String,
    version: u32,
    exported_at: String,
    #[serde(default)]
    app_version: String,
    includes_secrets: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    encryption: Option<EncryptedPayload>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    payload: Option<BackupPayload>,
}

/// Shared Rust-side stores coordinated by backup export and import.
#[derive(Clone)]
pub struct BackupStores {
    providers: ProviderStore,
    catalog: Arc<CatalogSettings>,
    web_tools: Arc<WebToolsSettings>,
    image_gen: Arc<ImageGenSettings>,
}

impl std::fmt::Debug for BackupStores {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BackupStores").finish_non_exhaustive()
    }
}

impl BackupStores {
    /// Connects to the process-wide shared stores.
    pub fn shared() -> Result<Self> {
        Ok(Self {
            providers: crate::providers::shared_store()?,
            catalog: crate::backend::catalog::shared_settings()?,
            web_tools: crate::backend::web_tools::shared_settings()?,
            image_gen: crate::backend::image_gen::shared_settings()?,
        })
    }

    #[cfg(test)]
    pub(crate) fn new(
        providers: ProviderStore,
        catalog: Arc<CatalogSettings>,
        web_tools: Arc<WebToolsSettings>,
        image_gen: Arc<ImageGenSettings>,
    ) -> Self {
        Self {
            providers,
            catalog,
            web_tools,
            image_gen,
        }
    }

    /// Exports all portable settings into an atomic `0o600` JSON backup file.
    pub fn export_to_path(&self, request: &BackupExportRequest) -> Result<BackupExportResult> {
        let target = non_empty_path(&request.path)?;
        let secret_policy = if request.include_secrets {
            SecretPolicy::Include
        } else {
            SecretPolicy::Redact
        };
        let web_secret_mode = if request.include_secrets {
            WebToolsSecretMode::Include
        } else {
            WebToolsSecretMode::Redact
        };
        let image_secret_mode = if request.include_secrets {
            ImageGenSecretMode::Include
        } else {
            ImageGenSecretMode::Redact
        };
        let envelope_secrets = if request.include_secrets {
            EnvelopeSecrets::Included
        } else {
            EnvelopeSecrets::Omitted
        };
        let password = normalize_password(request.password.as_deref());

        let providers = self.providers.export_backup(secret_policy);
        let provider_summary = summarize_backup_providers(&providers);
        let payload = BackupPayload {
            providers: Some(providers),
            catalog: Some(self.catalog.export_state()),
            web_tools: Some(self.web_tools.export_config(web_secret_mode)),
            image_gen: Some(self.image_gen.export_config(image_secret_mode)),
            grok_cli: Some(request.client_state.grok_cli.clone().normalize()),
            harness: Some(BackupHarnessSection {
                preferred_port: PortChoice::from_boundary(
                    request.client_state.preferred_proxy_port,
                ),
            }),
            desktop: Some(request.client_state.desktop),
            ui: Some(request.client_state.ui.clone().normalize()),
        };

        let envelope = build_envelope(
            payload,
            &request.app_version,
            envelope_secrets,
            password.as_deref(),
        )?;
        let mut bytes = serde_json::to_vec_pretty(&envelope)?;
        bytes.push(b'\n');

        if let Some(parent) = target.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent)?;
        }
        crate::storage::write_with_mode(target, &bytes, 0o600)?;

        Ok(BackupExportResult {
            path: target.to_string_lossy().into_owned(),
            file_name: display_file_name(target),
            encrypted: password.is_some(),
            includes_secrets: request.include_secrets,
            custom_provider_count: saturating_u32(provider_summary.custom_provider_count),
            model_count: saturating_u32(provider_summary.model_count),
            key_count: saturating_u32(provider_summary.key_count),
        })
    }

    /// Reads and validates a backup file without modifying any local store.
    pub fn inspect_path(&self, path: &str, password: Option<&str>) -> Result<BackupInspectResult> {
        let _ = self;
        let target = non_empty_path(path)?;
        let envelope = read_envelope(target)?;
        let file_name = display_file_name(target);
        let encrypted = envelope.encryption.is_some();

        match decode_payload(&envelope, password)? {
            DecodedEnvelope::NeedsPassword => Ok(BackupInspectResult {
                status: BackupInspectStatus::NeedsPassword,
                file_name,
                format_version: envelope.version,
                exported_at: envelope.exported_at,
                app_version: envelope.app_version,
                encrypted,
                includes_secrets: envelope.includes_secrets,
                preview: None,
            }),
            DecodedEnvelope::WrongPassword => Ok(BackupInspectResult {
                status: BackupInspectStatus::WrongPassword,
                file_name,
                format_version: envelope.version,
                exported_at: envelope.exported_at,
                app_version: envelope.app_version,
                encrypted,
                includes_secrets: envelope.includes_secrets,
                preview: None,
            }),
            DecodedEnvelope::Ready(payload) => {
                let secret_policy = if envelope.includes_secrets {
                    SecretPolicy::Include
                } else {
                    SecretPolicy::Redact
                };
                validate_payload(&payload, secret_policy)?;
                let preview = summarize_payload(&payload);
                Ok(BackupInspectResult {
                    status: BackupInspectStatus::Ready,
                    file_name,
                    format_version: envelope.version,
                    exported_at: envelope.exported_at,
                    app_version: envelope.app_version,
                    encrypted,
                    includes_secrets: envelope.includes_secrets,
                    preview: Some(preview),
                })
            }
        }
    }

    /// Validates and imports a backup according to `request.scope` and `request.mode`.
    ///
    /// Disk I/O and PBKDF2 key derivation run synchronously in [`Self::import_from_path_sync`]
    /// (called on the blocking pool from the native boundary); this wrapper then refreshes
    /// Local Magpie's async file watcher if providers changed.
    pub async fn import_from_path(
        &self,
        request: &BackupImportRequest,
    ) -> Result<BackupImportResult> {
        let stores = self.clone();
        let req = request.clone();
        let (result, refresh_magpie) =
            nsh_core::prelude::blocking(move || stores.import_from_path_sync(&req))
                .await
                .map_err(|error| Error::Runtime(format!("backup import task failed: {error}")))??;
        if refresh_magpie {
            self.providers.refresh_local_magpie_runtime().await;
        }
        Ok(result)
    }

    fn import_from_path_sync(
        &self,
        request: &BackupImportRequest,
    ) -> Result<(BackupImportResult, bool)> {
        let (envelope_secrets, secret_policy, payload) = decode_for_import(request)?;
        let preserve_existing_secrets =
            envelope_secrets == EnvelopeSecrets::Omitted && request.mode == BackupImportMode::Merge;
        let web_restore = if preserve_existing_secrets {
            WebToolsSecretRestoreMode::PreserveExisting
        } else {
            WebToolsSecretRestoreMode::Overwrite
        };
        let image_restore = if preserve_existing_secrets {
            ImageGenSecretRestoreMode::PreserveExisting
        } else {
            ImageGenSecretRestoreMode::Overwrite
        };

        // Snapshot pre-import Rust store state for best-effort rollback on disk errors.
        let prev_providers = self.providers.export_backup(SecretPolicy::Include);
        let prev_catalog = self.catalog.export_state();
        let prev_web_tools = self.web_tools.export_config(WebToolsSecretMode::Include);

        let touched_providers = payload.providers.is_some();
        let provider_stats = if let Some(ref providers) = payload.providers {
            self.providers
                .import_backup_sync(providers, request.mode.into(), secret_policy)?
        } else {
            ProviderImportStats::default()
        };

        if request.scope == BackupImportScope::ProvidersOnly {
            return Ok((
                build_import_result(
                    request,
                    envelope_secrets,
                    provider_stats,
                    BackupImportedClientState::default(),
                ),
                touched_providers,
            ));
        }

        if let Some(catalog) = payload.catalog
            && let Err(error) = self.catalog.replace_state(catalog)
        {
            self.rollback_providers(&prev_providers);
            return Err(error);
        }

        if let Some(web_tools) = payload.web_tools
            && let Err(error) = self.web_tools.replace_config(web_tools, web_restore)
        {
            self.rollback_catalog(prev_catalog);
            self.rollback_providers(&prev_providers);
            return Err(error);
        }

        if let Some(image_gen) = payload.image_gen
            && let Err(error) = self.image_gen.replace_config(image_gen, image_restore)
        {
            self.rollback_web_tools(prev_web_tools);
            self.rollback_catalog(prev_catalog);
            self.rollback_providers(&prev_providers);
            return Err(error);
        }

        let imported_client_state = BackupImportedClientState {
            harness: payload.harness.map(|section| BackupPortPreference {
                preferred_proxy_port: section.preferred_port.as_boundary(),
            }),
            grok_cli: payload.grok_cli.map(GrokCliSettings::normalize),
            desktop: payload.desktop,
            ui: payload.ui.map(BackupUiPreferences::normalize),
        };

        Ok((
            build_import_result(
                request,
                envelope_secrets,
                provider_stats,
                imported_client_state,
            ),
            touched_providers,
        ))
    }

    fn rollback_providers(&self, previous: &[CustomProviderRecord]) {
        if let Err(error) = self.providers.restore_backup_raw_sync(previous) {
            tracing::error!(%error, "failed to roll back providers after backup import error");
        }
    }

    fn rollback_catalog(&self, previous: CatalogState) {
        if let Err(error) = self.catalog.replace_state(previous) {
            tracing::error!(%error, "failed to roll back catalog settings after backup import error");
        }
    }

    fn rollback_web_tools(&self, previous: WebToolsConfig) {
        if let Err(error) = self
            .web_tools
            .replace_config(previous, WebToolsSecretRestoreMode::Overwrite)
        {
            tracing::error!(%error, "failed to roll back web tools settings after backup import error");
        }
    }
}

/// Opens the native save-file dialog for exporting a JSON backup.
pub async fn pick_export_path(suggested_name: String) -> Option<String> {
    let trimmed = suggested_name.trim();
    let file_name = if trimmed.is_empty() {
        default_backup_filename()
    } else {
        trimmed.to_owned()
    };
    let dialog = SaveDialog::new()
        .file_name(file_name)
        .filter(FileFilter::new("JSON", ["json"]));
    match pick_save_path(dialog).await {
        Ok(Some(path)) => Some(path.to_string_lossy().into_owned()),
        Ok(None) => None,
        Err(error) => {
            tracing::warn!(%error, "native backup save dialog could not show");
            None
        }
    }
}

/// Opens the native open-file dialog for selecting a JSON backup to import.
pub async fn pick_import_path() -> Option<String> {
    let dialog = OpenDialog::files().filter(FileFilter::new("JSON", ["json"]));
    match pick_paths(dialog).await {
        Ok(Some(paths)) => paths
            .into_iter()
            .next()
            .map(|path| path.to_string_lossy().into_owned()),
        Ok(None) => None,
        Err(error) => {
            tracing::warn!(%error, "native backup open dialog could not show");
            None
        }
    }
}

fn default_backup_filename() -> String {
    format!(
        "cursor-byok-next-backup-{}.json",
        Utc::now().format("%Y%m%d-%H%M%S")
    )
}

enum DecodedEnvelope {
    NeedsPassword,
    WrongPassword,
    Ready(Box<BackupPayload>),
}

fn build_envelope(
    payload: BackupPayload,
    app_version: &str,
    secrets: EnvelopeSecrets,
    password: Option<&str>,
) -> Result<BackupEnvelope> {
    let exported_at = Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    let app_version = app_version.trim().to_owned();
    let includes_secrets = secrets == EnvelopeSecrets::Included;
    if let Some(password) = password {
        let plaintext = serde_json::to_vec(&payload)?;
        let aad = envelope_aad(BACKUP_FORMAT, BACKUP_VERSION, secrets);
        let encryption = encrypt_payload(&plaintext, password, &aad)?;
        Ok(BackupEnvelope {
            format: BACKUP_FORMAT.to_owned(),
            version: BACKUP_VERSION,
            exported_at,
            app_version,
            includes_secrets,
            encryption: Some(encryption),
            payload: None,
        })
    } else {
        Ok(BackupEnvelope {
            format: BACKUP_FORMAT.to_owned(),
            version: BACKUP_VERSION,
            exported_at,
            app_version,
            includes_secrets,
            encryption: None,
            payload: Some(payload),
        })
    }
}

fn read_envelope(path: &Path) -> Result<BackupEnvelope> {
    let meta = fs::metadata(path)?;
    if meta.len() > MAX_BACKUP_FILE_BYTES {
        return Err(Error::Config(format!(
            "backup file exceeds the {} MiB limit",
            MAX_BACKUP_FILE_BYTES / (1024 * 1024)
        )));
    }
    let raw = fs::read_to_string(path)?;
    let envelope: BackupEnvelope = serde_json::from_str(&raw)
        .map_err(|error| Error::Config(format!("invalid backup JSON: {error}")))?;
    if envelope.format != BACKUP_FORMAT {
        return Err(Error::Config(format!(
            "unrecognized backup format '{}'",
            envelope.format
        )));
    }
    if envelope.version != BACKUP_VERSION {
        return Err(Error::Config(format!(
            "unsupported backup version {} (supported: {BACKUP_VERSION})",
            envelope.version
        )));
    }
    match (&envelope.encryption, &envelope.payload) {
        (Some(_), None) | (None, Some(_)) => Ok(envelope),
        (Some(_), Some(_)) => Err(Error::Config(
            "backup file cannot contain both encrypted and plaintext payloads".into(),
        )),
        (None, None) => Err(Error::Config("backup file is missing its payload".into())),
    }
}

fn decode_payload(envelope: &BackupEnvelope, password: Option<&str>) -> Result<DecodedEnvelope> {
    if let Some(ref encrypted) = envelope.encryption {
        let Some(password) = normalize_password(password) else {
            return Ok(DecodedEnvelope::NeedsPassword);
        };
        let secrets = if envelope.includes_secrets {
            EnvelopeSecrets::Included
        } else {
            EnvelopeSecrets::Omitted
        };
        let aad = envelope_aad(&envelope.format, envelope.version, secrets);
        let plaintext = match decrypt_payload(encrypted, &password, &aad) {
            Ok(bytes) => bytes,
            Err(DecryptError::WrongPassword) => return Ok(DecodedEnvelope::WrongPassword),
            Err(DecryptError::InvalidEnvelope(message)) => return Err(Error::Config(message)),
        };
        let payload: BackupPayload = serde_json::from_slice(&plaintext).map_err(|error| {
            Error::Config(format!(
                "decrypted backup payload is not valid JSON: {error}"
            ))
        })?;
        return Ok(DecodedEnvelope::Ready(Box::new(payload)));
    }

    let payload = envelope
        .payload
        .clone()
        .ok_or_else(|| Error::Config("backup file is missing its payload".into()))?;
    Ok(DecodedEnvelope::Ready(Box::new(payload)))
}

fn decode_for_import(
    request: &BackupImportRequest,
) -> Result<(EnvelopeSecrets, SecretPolicy, Box<BackupPayload>)> {
    let target = non_empty_path(&request.path)?;
    let envelope = read_envelope(target)?;
    let payload = match decode_payload(&envelope, request.password.as_deref())? {
        DecodedEnvelope::NeedsPassword => {
            return Err(Error::Config(
                "a password is required to decrypt this backup".into(),
            ));
        }
        DecodedEnvelope::WrongPassword => {
            return Err(Error::Config(
                "incorrect backup password or corrupted backup file".into(),
            ));
        }
        DecodedEnvelope::Ready(payload) => payload,
    };
    let secret_policy = if envelope.includes_secrets {
        SecretPolicy::Include
    } else {
        SecretPolicy::Redact
    };
    let envelope_secrets = if envelope.includes_secrets {
        EnvelopeSecrets::Included
    } else {
        EnvelopeSecrets::Omitted
    };
    validate_payload(&payload, secret_policy)?;
    if request.scope == BackupImportScope::ProvidersOnly && payload.providers.is_none() {
        return Err(Error::Config(
            "this backup does not contain any providers or models".into(),
        ));
    }
    Ok((envelope_secrets, secret_policy, payload))
}

fn validate_payload(payload: &BackupPayload, secrets: SecretPolicy) -> Result<()> {
    if let Some(ref providers) = payload.providers {
        ProviderStore::validate_backup(providers, secrets)?;
    }
    Ok(())
}

fn summarize_payload(payload: &BackupPayload) -> BackupPreview {
    let mut sections = Vec::new();
    let provider_summary = payload.providers.as_deref().map(summarize_backup_providers);
    if let Some(summary) = provider_summary {
        sections.push(BackupSection::Providers);
        if summary.has_local_magpie {
            sections.push(BackupSection::LocalMagpie);
        }
    }
    if payload.catalog.is_some() {
        sections.push(BackupSection::Catalog);
    }
    if payload.web_tools.is_some() {
        sections.push(BackupSection::WebTools);
    }
    if payload.image_gen.is_some() {
        sections.push(BackupSection::ImageGen);
    }
    if payload.grok_cli.is_some() {
        sections.push(BackupSection::GrokCli);
    }
    if payload.harness.is_some() {
        sections.push(BackupSection::PreferredPort);
    }
    if payload.desktop.is_some() {
        sections.push(BackupSection::Desktop);
    }
    if payload.ui.is_some() {
        sections.push(BackupSection::Ui);
    }

    let summary = provider_summary.unwrap_or_default();
    BackupPreview {
        custom_provider_count: saturating_u32(summary.custom_provider_count),
        model_count: saturating_u32(summary.model_count),
        key_count: saturating_u32(summary.key_count),
        sections,
    }
}

fn build_import_result(
    request: &BackupImportRequest,
    secrets: EnvelopeSecrets,
    stats: ProviderImportStats,
    imported_client_state: BackupImportedClientState,
) -> BackupImportResult {
    BackupImportResult {
        scope: request.scope,
        mode: request.mode,
        includes_secrets: secrets == EnvelopeSecrets::Included,
        custom_provider_count: saturating_u32(stats.total_custom_providers),
        added_providers: saturating_u32(stats.added_providers),
        updated_providers: saturating_u32(stats.updated_providers),
        preserved_providers: saturating_u32(stats.preserved_providers),
        model_count: saturating_u32(stats.total_models),
        imported_client_state,
    }
}

fn normalize_password(raw: Option<&str>) -> Option<String> {
    raw.filter(|value| !value.is_empty()).map(ToOwned::to_owned)
}

fn non_empty_path(raw: &str) -> Result<&Path> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(Error::Config("backup file path must not be empty".into()));
    }
    Ok(Path::new(trimmed))
}

fn display_file_name(path: &Path) -> String {
    path.file_name().map_or_else(
        || path.to_string_lossy().into_owned(),
        |name| name.to_string_lossy().into_owned(),
    )
}

fn saturating_u32(value: usize) -> u32 {
    u32::try_from(value).unwrap_or(u32::MAX)
}

const fn default_true() -> bool {
    true
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use tempfile::TempDir;

    use super::*;
    use crate::{
        backend::{
            ContextPreset,
            catalog::OfficialModels,
            image_gen::{ImageGenCredentialSource, ImageGenMode, ImageGenPatch, ImageGenProtocol},
            web_tools::{
                FetchProviderKind, SearchProviderKind, SearchProviderPatch, WebToolMode,
                WebToolsPatch,
            },
        },
        loop_service::{AskQuestionGuidance, AskQuestionMode, AskQuestionSettings, SubagentMode},
        providers::{AddModelInput, ModelHeader, ProtocolKind, Toggle},
    };

    struct TestEnv {
        dir: TempDir,
        stores: BackupStores,
        providers: ProviderStore,
        catalog: Arc<CatalogSettings>,
        web_tools: Arc<WebToolsSettings>,
        image_gen: Arc<ImageGenSettings>,
    }

    impl TestEnv {
        fn new() -> Self {
            let dir = TempDir::new().unwrap();
            let root = dir.path();
            let magpie_cfg = root.join("magpie-cfg");
            let magpie_cache = root.join("magpie-cache");
            fs::create_dir_all(&magpie_cfg).unwrap();
            fs::create_dir_all(&magpie_cache).unwrap();

            let providers = ProviderStore::at_with_local_magpie(
                root.join("providers.json"),
                magpie_cfg.to_str().unwrap(),
                magpie_cache.to_str().unwrap(),
            )
            .unwrap();
            let catalog = Arc::new(CatalogSettings::at(root.join("catalog.json")));
            let web_tools = Arc::new(WebToolsSettings::at(root.join("web-tools.json")));
            let image_gen = Arc::new(ImageGenSettings::at(root.join("image-gen.json")));
            let stores = BackupStores::new(
                providers.clone(),
                Arc::clone(&catalog),
                Arc::clone(&web_tools),
                Arc::clone(&image_gen),
            );
            Self {
                dir,
                stores,
                providers,
                catalog,
                web_tools,
                image_gen,
            }
        }

        fn path(&self, name: &str) -> String {
            self.dir.path().join(name).to_string_lossy().into_owned()
        }
    }

    fn sample_client_state() -> BackupClientState {
        BackupClientState {
            preferred_proxy_port: Some(41234),
            grok_cli: GrokCliSettings {
                prompt_suggestions: false,
                prompt_suggestions_model: Some("custom:acme/gpt-5".into()),
                prompt_suggestions_reasoning_effort: Some("low".into()),
                turn_summary: false,
                title_refresh: true,
                session_recap: false,
                session_summary_model: Some("custom:acme/gpt-5".into()),
                session_summary_reasoning_effort: Some("high".into()),
            },
            desktop: BackupDesktopPreferences {
                show_dock_icon: false,
                silent_start: true,
                interface_font: InterfaceFont::Enhanced,
            },
            ui: BackupUiPreferences {
                appearance: AppAppearance::Dark,
                locale: Some("en-US".into()),
                auto_update_check: false,
            },
        }
    }

    fn seed_source(env: &TestEnv) -> String {
        let (acme_id, _) = env
            .providers
            .create_provider(
                "Acme",
                "https://acme.example/v1",
                ProtocolKind::OpenAiResponses,
                Some("Primary"),
                Some("sk-acme-secret-123456"),
            )
            .unwrap();
        env.providers
            .add_models(
                &acme_id,
                vec![AddModelInput {
                    id: "gpt-5".into(),
                    display_name: "GPT-5".into(),
                    headers: vec![ModelHeader {
                        name: "x-custom-auth".into(),
                        value: "header-secret-xyz".into(),
                    }],
                    ..AddModelInput::default()
                }],
            )
            .unwrap();

        env.catalog
            .set_default_context(ContextPreset::K500)
            .unwrap();
        env.catalog
            .set_official_models(OfficialModels::Hidden)
            .unwrap();
        env.catalog
            .set_auto_review_model(Some(format!("custom:{acme_id}/gpt-5")))
            .unwrap();
        env.catalog
            .set_auto_review_reasoning_effort(Some("medium".into()))
            .unwrap();
        env.catalog
            .set_commit_message_model(Some(format!("custom:{acme_id}/gpt-5")))
            .unwrap();
        env.catalog
            .set_ask_question(AskQuestionSettings {
                enabled_modes: vec![AskQuestionMode::Agent],
                anti_tool_description: false,
                guidance: AskQuestionGuidance::Full,
                anti_user_rule: true,
                anti_system_reminder: true,
                auto_reject_first: true,
            })
            .unwrap();
        env.catalog.set_subagent_mode(SubagentMode::Async).unwrap();

        env.web_tools
            .update(&WebToolsPatch {
                search_mode: WebToolMode::Local,
                search_providers: vec![SearchProviderPatch {
                    kind: SearchProviderKind::Tavily,
                    enabled: true,
                    api_key: Some("tvly-secret-999999".into()),
                    base_url: None,
                    model_id: None,
                    reasoning_effort: None,
                    grok_protocol: None,
                    grok_x_search: None,
                }],
                search_parallel: true,
                search_max_results: 15,
                fetch_mode: WebToolMode::Local,
                fetch_provider: FetchProviderKind::Jina,
                fetch_andi_api_key: None,
                fetch_andi_base_url: None,
                fetch_jina_api_key: Some("jina-secret-888888".into()),
                fetch_firecrawl_api_key: None,
                fetch_firecrawl_base_url: None,
            })
            .unwrap();

        env.image_gen
            .update(&ImageGenPatch {
                mode: ImageGenMode::Local,
                protocol: ImageGenProtocol::Gemini,
                credential_source: ImageGenCredentialSource::Custom,
                provider_id: None,
                model: Some("imagen-4".into()),
                base_url: Some("https://img.example/v1".into()),
                api_key: Some("img-secret-777777".into()),
            })
            .unwrap();

        acme_id
    }

    fn assert_full_replace_state(dst: &TestEnv, acme_id: &str, imported: &BackupImportResult) {
        let dst_providers = dst.providers.snapshot();
        assert!(
            dst_providers.providers.iter().any(|p| p.id == acme_id),
            "imported custom provider must exist"
        );
        assert!(
            !dst_providers
                .providers
                .iter()
                .any(|p| p.name == "LocalOnly"),
            "replace mode must drop local-only custom providers"
        );
        assert!(
            dst_providers
                .providers
                .iter()
                .any(|p| p.kind == crate::providers::ProviderKind::LocalMagpie),
            "Local Magpie singleton must remain present"
        );
        assert_eq!(dst.catalog.default_context(), ContextPreset::K500);
        assert!(dst.catalog.hide_official_models());
        assert_eq!(
            dst.catalog.auto_review_model().as_deref(),
            Some(format!("custom:{acme_id}/gpt-5").as_str())
        );
        assert_eq!(dst.catalog.subagent_mode(), SubagentMode::Async);
        assert_eq!(
            dst.web_tools.config().fetch.jina_api_key,
            "jina-secret-888888"
        );
        assert_eq!(dst.image_gen.config().api_key, "img-secret-777777");
        assert_eq!(
            imported.imported_client_state.harness,
            Some(BackupPortPreference {
                preferred_proxy_port: Some(41234),
            })
        );
        assert_eq!(
            imported.imported_client_state.desktop,
            Some(sample_client_state().desktop)
        );
        assert_eq!(
            imported.imported_client_state.ui,
            Some(sample_client_state().ui)
        );
    }

    #[tokio::test]
    async fn plaintext_export_inspect_and_full_replace_round_trip() {
        let src = TestEnv::new();
        let acme_id = seed_source(&src);
        let backup_path = src.path("full-backup.json");

        let exported = src
            .stores
            .export_to_path(&BackupExportRequest {
                path: backup_path.clone(),
                include_secrets: true,
                password: None,
                app_version: "0.1.6".into(),
                client_state: sample_client_state(),
            })
            .unwrap();
        assert!(!exported.encrypted, "expected plaintext export");
        assert!(exported.includes_secrets, "expected secrets included");
        assert_eq!(exported.custom_provider_count, 1);
        assert_eq!(exported.model_count, 1);
        assert_eq!(exported.key_count, 1);

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&backup_path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600, "backup file must be owner-read/write only");
        }

        let dst = TestEnv::new();
        dst.providers
            .create_provider(
                "LocalOnly",
                "https://local.example/v1",
                ProtocolKind::OpenAiChat,
                None,
                None,
            )
            .unwrap();
        let auto_review_rx = dst.catalog.subscribe_auto_review();
        let subagent_rx = dst.catalog.subscribe_subagent_mode();

        let inspected = dst.stores.inspect_path(&backup_path, None).unwrap();
        assert_eq!(inspected.status, BackupInspectStatus::Ready);
        let preview = inspected.preview.unwrap();
        assert_eq!(preview.custom_provider_count, 1);
        assert!(preview.sections.contains(&BackupSection::Providers));
        assert!(preview.sections.contains(&BackupSection::Catalog));
        assert!(preview.sections.contains(&BackupSection::WebTools));
        assert!(preview.sections.contains(&BackupSection::ImageGen));

        let imported = dst
            .stores
            .import_from_path(&BackupImportRequest {
                path: backup_path,
                scope: BackupImportScope::All,
                mode: BackupImportMode::Replace,
                password: None,
            })
            .await
            .unwrap();
        assert_eq!(imported.scope, BackupImportScope::All);
        assert_eq!(imported.added_providers, 1);
        assert_eq!(imported.preserved_providers, 0);
        assert!(auto_review_rx.has_changed().unwrap());
        assert!(subagent_rx.has_changed().unwrap());
        assert_full_replace_state(&dst, &acme_id, &imported);
    }

    #[tokio::test]
    async fn encrypted_backup_prompts_rejects_wrong_password_and_imports_with_right_password() {
        let src = TestEnv::new();
        let _acme = seed_source(&src);
        let backup_path = src.path("encrypted-backup.json");

        let exported = src
            .stores
            .export_to_path(&BackupExportRequest {
                path: backup_path.clone(),
                include_secrets: true,
                password: Some("correct-horse-battery".into()),
                app_version: "0.1.6".into(),
                client_state: sample_client_state(),
            })
            .unwrap();
        assert!(exported.encrypted);

        let raw = fs::read_to_string(&backup_path).unwrap();
        assert!(
            !raw.contains("sk-acme-secret-123456"),
            "encrypted backup must not contain plaintext secrets"
        );
        assert!(
            !raw.contains("tvly-secret-999999"),
            "encrypted backup must not contain plaintext web tool keys"
        );

        let dst = TestEnv::new();
        let needs_pw = dst.stores.inspect_path(&backup_path, None).unwrap();
        assert_eq!(needs_pw.status, BackupInspectStatus::NeedsPassword);
        assert!(needs_pw.preview.is_none());

        let wrong_pw = dst
            .stores
            .inspect_path(&backup_path, Some("wrong-password"))
            .unwrap();
        assert_eq!(wrong_pw.status, BackupInspectStatus::WrongPassword);
        assert!(wrong_pw.preview.is_none());

        let ready = dst
            .stores
            .inspect_path(&backup_path, Some("correct-horse-battery"))
            .unwrap();
        assert_eq!(ready.status, BackupInspectStatus::Ready);
        assert_eq!(ready.preview.unwrap().custom_provider_count, 1);

        let imported = dst
            .stores
            .import_from_path(&BackupImportRequest {
                path: backup_path,
                scope: BackupImportScope::All,
                mode: BackupImportMode::Merge,
                password: Some("correct-horse-battery".into()),
            })
            .await
            .unwrap();
        assert_eq!(imported.custom_provider_count, 1);
        assert_eq!(dst.image_gen.config().api_key, "img-secret-777777");
    }

    fn seed_destination_tool_secrets(dst: &TestEnv) {
        dst.web_tools
            .update(&WebToolsPatch {
                search_mode: WebToolMode::Local,
                search_providers: vec![SearchProviderPatch {
                    kind: SearchProviderKind::Tavily,
                    enabled: false,
                    api_key: Some("tvly-local-keep".into()),
                    base_url: None,
                    model_id: None,
                    reasoning_effort: None,
                    grok_protocol: None,
                    grok_x_search: None,
                }],
                search_parallel: false,
                search_max_results: 10,
                fetch_mode: WebToolMode::Local,
                fetch_provider: FetchProviderKind::Builtin,
                fetch_andi_api_key: None,
                fetch_andi_base_url: None,
                fetch_jina_api_key: Some("jina-local-keep".into()),
                fetch_firecrawl_api_key: None,
                fetch_firecrawl_base_url: None,
            })
            .unwrap();
        dst.image_gen
            .update(&ImageGenPatch {
                mode: ImageGenMode::Upstream,
                protocol: ImageGenProtocol::OpenAiImages,
                credential_source: ImageGenCredentialSource::Custom,
                provider_id: None,
                model: None,
                base_url: None,
                api_key: Some("img-local-keep".into()),
            })
            .unwrap();
    }

    async fn seed_destination_with_local_secrets(src: &TestEnv, acme_id: &str) -> TestEnv {
        let seed_full_path = src.path("seed-dst.json");
        src.stores
            .export_to_path(&BackupExportRequest {
                path: seed_full_path.clone(),
                include_secrets: true,
                password: None,
                app_version: "0.1.6".into(),
                client_state: sample_client_state(),
            })
            .unwrap();
        let dst = TestEnv::new();
        dst.stores
            .import_from_path(&BackupImportRequest {
                path: seed_full_path,
                scope: BackupImportScope::ProvidersOnly,
                mode: BackupImportMode::Replace,
                password: None,
            })
            .await
            .unwrap();
        dst.providers
            .update_provider(
                acme_id,
                "Acme Old",
                "https://old.example/v1",
                ProtocolKind::OpenAiChat,
            )
            .unwrap();
        let existing_key_id = dst
            .providers
            .snapshot()
            .providers
            .into_iter()
            .find(|p| p.id == acme_id)
            .unwrap()
            .keys[0]
            .id
            .clone();
        dst.providers
            .update_key(
                acme_id,
                &existing_key_id,
                "LocalKey",
                Some("sk-dst-local-key-0001"),
            )
            .unwrap();
        dst.providers
            .update_models(
                acme_id,
                vec![crate::providers::ModelUpdate {
                    model_id: "gpt-5".into(),
                    display_name: "Old GPT-5".into(),
                    protocol: None,
                    images: false,
                    max_output_tokens: None,
                    context_window: None,
                    price: None,
                    efforts: None,
                    fast: true,
                    call_id_policy: crate::providers::CallIdPolicy::default(),
                    system_prompt: None,
                    headers: vec![ModelHeader {
                        name: "x-local-header".into(),
                        value: "keep-me".into(),
                    }],
                }],
            )
            .unwrap();
        dst.providers
            .create_provider(
                "KeepMe",
                "https://keep.example/v1",
                ProtocolKind::Anthropic,
                Some("KeepKey"),
                Some("sk-keep-me-12345"),
            )
            .unwrap();
        seed_destination_tool_secrets(&dst);
        dst
    }

    #[tokio::test]
    async fn redacted_export_strips_secrets_and_merge_preserves_existing_local_keys() {
        let src = TestEnv::new();
        let acme_id = seed_source(&src);
        let backup_path = src.path("redacted-backup.json");

        let exported = src
            .stores
            .export_to_path(&BackupExportRequest {
                path: backup_path.clone(),
                include_secrets: false,
                password: None,
                app_version: "0.1.6".into(),
                client_state: sample_client_state(),
            })
            .unwrap();
        assert!(!exported.includes_secrets);
        assert_eq!(exported.key_count, 0);

        let raw = fs::read_to_string(&backup_path).unwrap();
        for leaked in [
            "sk-acme-secret-123456",
            "header-secret-xyz",
            "tvly-secret-999999",
            "jina-secret-888888",
            "img-secret-777777",
        ] {
            assert!(
                !raw.contains(leaked),
                "redacted backup leaked secret '{leaked}'"
            );
        }

        let dst = seed_destination_with_local_secrets(&src, &acme_id).await;
        let imported = dst
            .stores
            .import_from_path(&BackupImportRequest {
                path: backup_path,
                scope: BackupImportScope::All,
                mode: BackupImportMode::Merge,
                password: None,
            })
            .await
            .unwrap();
        assert_eq!(imported.updated_providers, 1);
        assert_eq!(imported.preserved_providers, 1);
        assert_eq!(imported.custom_provider_count, 2);

        let dst_snap = dst.providers.snapshot();
        let acme = dst_snap.providers.iter().find(|p| p.id == acme_id).unwrap();
        assert_eq!(acme.base_url, "https://acme.example/v1");
        assert_eq!(acme.protocol, ProtocolKind::OpenAiResponses);
        assert_eq!(
            acme.keys.len(),
            1,
            "local keys must be preserved on redacted merge"
        );
        assert_eq!(acme.keys[0].label, "LocalKey");
        let model = acme.models.iter().find(|m| m.id == "gpt-5").unwrap();
        assert_eq!(model.display_name, "GPT-5");
        assert_eq!(
            model.headers.len(),
            1,
            "local model headers must be preserved"
        );
        assert_eq!(model.headers[0].value, "keep-me");
        assert!(
            dst_snap.providers.iter().any(|p| p.name == "KeepMe"),
            "merge mode must keep local-only provider"
        );
        let tavily = dst
            .web_tools
            .config()
            .search
            .providers
            .into_iter()
            .find(|p| p.kind == SearchProviderKind::Tavily)
            .unwrap();
        assert!(tavily.enabled);
        assert_eq!(tavily.api_key, "tvly-local-keep");
        assert_eq!(dst.web_tools.config().fetch.jina_api_key, "jina-local-keep");
        assert_eq!(dst.image_gen.config().api_key, "img-local-keep");
    }

    #[tokio::test]
    async fn providers_only_scope_leaves_all_other_settings_untouched() {
        let src = TestEnv::new();
        let acme_id = seed_source(&src);
        let backup_path = src.path("providers-only-test.json");
        src.stores
            .export_to_path(&BackupExportRequest {
                path: backup_path.clone(),
                include_secrets: true,
                password: None,
                app_version: "0.1.6".into(),
                client_state: sample_client_state(),
            })
            .unwrap();

        let dst = TestEnv::new();
        dst.providers
            .create_provider(
                "LocalOnly",
                "https://local.example/v1",
                ProtocolKind::OpenAiChat,
                None,
                None,
            )
            .unwrap();
        dst.catalog
            .set_default_context(ContextPreset::K800)
            .unwrap();
        dst.catalog.set_subagent_mode(SubagentMode::Sync).unwrap();
        dst.image_gen
            .update(&ImageGenPatch {
                mode: ImageGenMode::Upstream,
                protocol: ImageGenProtocol::OpenAiImages,
                credential_source: ImageGenCredentialSource::Provider,
                provider_id: None,
                model: None,
                base_url: None,
                api_key: Some("stay-untouched".into()),
            })
            .unwrap();

        // First test ProvidersOnly + Merge
        let merged = dst
            .stores
            .import_from_path(&BackupImportRequest {
                path: backup_path.clone(),
                scope: BackupImportScope::ProvidersOnly,
                mode: BackupImportMode::Merge,
                password: None,
            })
            .await
            .unwrap();
        assert_eq!(merged.scope, BackupImportScope::ProvidersOnly);
        assert_eq!(merged.added_providers, 1);
        assert_eq!(merged.preserved_providers, 1);
        assert_eq!(
            merged.imported_client_state,
            BackupImportedClientState::default()
        );
        assert_eq!(dst.catalog.default_context(), ContextPreset::K800);
        assert!(!dst.catalog.hide_official_models());
        assert_eq!(dst.catalog.subagent_mode(), SubagentMode::Sync);
        assert_eq!(dst.image_gen.config().api_key, "stay-untouched");
        assert!(
            dst.providers
                .snapshot()
                .providers
                .iter()
                .any(|p| p.id == acme_id)
        );
        assert!(
            dst.providers
                .snapshot()
                .providers
                .iter()
                .any(|p| p.name == "LocalOnly")
        );

        // Then test ProvidersOnly + Replace (drops LocalOnly, still keeps catalog/image_gen untouched)
        let replaced = dst
            .stores
            .import_from_path(&BackupImportRequest {
                path: backup_path,
                scope: BackupImportScope::ProvidersOnly,
                mode: BackupImportMode::Replace,
                password: None,
            })
            .await
            .unwrap();
        assert_eq!(replaced.custom_provider_count, 1);
        assert_eq!(replaced.preserved_providers, 0);
        assert_eq!(
            replaced.imported_client_state,
            BackupImportedClientState::default()
        );
        assert!(
            !dst.providers
                .snapshot()
                .providers
                .iter()
                .any(|p| p.name == "LocalOnly")
        );
        assert_eq!(dst.catalog.default_context(), ContextPreset::K800);
        assert_eq!(dst.image_gen.config().api_key, "stay-untouched");
    }

    #[tokio::test]
    async fn invalid_backups_are_rejected_without_modifying_existing_state() {
        let env = TestEnv::new();
        let (existing_id, _) = env
            .providers
            .create_provider(
                "Existing",
                "https://existing.example/v1",
                ProtocolKind::OpenAiChat,
                Some("K"),
                Some("sk-existing"),
            )
            .unwrap();
        env.providers
            .set_provider_enabled(&existing_id, Toggle::Enabled)
            .await
            .unwrap();

        // 1. Unrecognized format
        let wrong_format = env.path("wrong-format.json");
        fs::write(
            &wrong_format,
            r#"{"format":"other","version":1,"exportedAt":"2026-01-01T00:00:00Z","includesSecrets":false,"payload":{}}"#,
        )
        .unwrap();
        assert!(env.stores.inspect_path(&wrong_format, None).is_err());

        // 2. Unsupported version
        let bad_version = env.path("bad-version.json");
        fs::write(
            &bad_version,
            r#"{"format":"cursor-byok-next-backup","version":99,"exportedAt":"2026-01-01T00:00:00Z","includesSecrets":false,"payload":{}}"#,
        )
        .unwrap();
        assert!(env.stores.inspect_path(&bad_version, None).is_err());

        // 3. Invalid provider URL inside payload
        let bad_url = env.path("bad-url.json");
        fs::write(
            &bad_url,
            r#"{"format":"cursor-byok-next-backup","version":1,"exportedAt":"2026-01-01T00:00:00Z","includesSecrets":false,"payload":{"providers":[{"id":"bad","name":"Bad","kind":"custom","baseUrl":"ftp://nope","protocol":"openai-chat","enabled":true,"keys":[],"models":[]}]}}"#,
        )
        .unwrap();
        assert!(
            env.stores
                .import_from_path(&BackupImportRequest {
                    path: bad_url,
                    scope: BackupImportScope::All,
                    mode: BackupImportMode::Replace,
                    password: None,
                })
                .await
                .is_err()
        );

        // 4. ProvidersOnly on backup without providers section
        let no_providers = env.path("no-providers.json");
        fs::write(
            &no_providers,
            r#"{"format":"cursor-byok-next-backup","version":1,"exportedAt":"2026-01-01T00:00:00Z","includesSecrets":false,"payload":{"catalog":{"defaultContext":"500k"}}}"#,
        )
        .unwrap();
        assert!(
            env.stores
                .import_from_path(&BackupImportRequest {
                    path: no_providers,
                    scope: BackupImportScope::ProvidersOnly,
                    mode: BackupImportMode::Merge,
                    password: None,
                })
                .await
                .is_err()
        );

        // Existing provider must remain intact.
        let snap = env.providers.snapshot();
        assert!(
            snap.providers.iter().any(|p| p.id == existing_id),
            "failed imports must never mutate existing providers"
        );
    }
}
