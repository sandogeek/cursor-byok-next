//! Containerized `.byokplugin` validation, atomic install/update/uninstall,
//! crash recovery, first-launch bundled seeding, and integrity verification.

use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    fs,
    io::{self, Cursor, Read as _, Write as _},
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};
use uuid::Uuid;
use zip::{CompressionMethod, ZipArchive};

use builtin_magpie::BUNDLED_PLUGINS;

use crate::plugins::{
    Error, Result,
    manifest::{self, PluginManifest, PluginOrigin},
};

pub(crate) const PLUGIN_PACKAGE_EXTENSION: &str = "byokplugin";

const STATE_FILE: &str = ".state.json";
const STAGING_DIR: &str = ".staging";
const BACKUP_DIR: &str = ".backup";
const RETAINED_DIR: &str = ".retained";
pub(crate) const PACKAGE_FILES_MARKER: &str = ".package-files.json";

const MAX_ARCHIVE_BYTES: u64 = 64 * 1024 * 1024;
const MAX_ZIP_ENTRIES: usize = 512;
const MAX_ENTRY_BYTES: u64 = 16 * 1024 * 1024;
const MAX_TOTAL_BYTES: u64 = 64 * 1024 * 1024;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct InstallStateFile {
    #[serde(default)]
    pub bundled_seeded: HashSet<String>,
    #[serde(default)]
    pub plugins: BTreeMap<String, InstalledPackageRecord>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct InstalledPackageRecord {
    pub origin: PluginOrigin,
    #[serde(default)]
    pub package_files: Vec<String>,
    #[serde(default)]
    pub file_hashes: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub installed_version: Option<String>,
}

#[derive(Clone, Debug)]
pub(crate) struct InstalledMetadata {
    pub origin: PluginOrigin,
    pub unverified: bool,
    pub bundled_update_version: Option<String>,
}

#[derive(Clone, Debug)]
pub(crate) struct InstallOutcome {
    pub manifest: PluginManifest,
    pub origin: PluginOrigin,
    pub updated: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RestoreRetained {
    Restore,
    Discard,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RetainedAction {
    Keep,
    Remove,
}

#[derive(Clone, Debug)]
pub(crate) struct PackagePreview {
    pub manifest: PluginManifest,
    pub is_update: bool,
    pub has_retained_data: bool,
    pub fingerprint: manifest::PermissionFingerprint,
    pub diff: Option<manifest::PermissionDiff>,
    pub archive_sha256: String,
}

pub(crate) struct StagedInstall {
    pub plugin_id: String,
    pub origin: PluginOrigin,
    pub restore: RestoreRetained,
    pub updated: bool,
    pub target_dir: PathBuf,
    pub stage_dir: PathBuf,
    pub backup_dir: PathBuf,
    pub retained_dir: PathBuf,
    pub files: BTreeMap<String, Vec<u8>>,
    pub manifest: PluginManifest,
    stage_guard: StagingGuard,
}

struct StagingGuard {
    path: PathBuf,
    armed: bool,
}

impl StagingGuard {
    fn new(path: PathBuf) -> Self {
        Self { path, armed: true }
    }

    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for StagingGuard {
    fn drop(&mut self) {
        if self.armed {
            let _ = fs::remove_dir_all(&self.path);
        }
    }
}

/// Ensures `plugins_dir` exists, finishes/rolls back any crash-interrupted
/// operations, seeds bundled plugins on first launch, and returns current state.
pub(crate) fn prepare_plugins_dir(plugins_dir: &Path) -> Result<InstallStateFile> {
    ensure_dir(plugins_dir)?;
    recover_pending_operations(plugins_dir);
    let mut state = load_state(plugins_dir)?;
    seed_bundled_plugins(plugins_dir, &mut state)?;
    Ok(state)
}

fn read_archive_file(archive_path: &Path) -> Result<Vec<u8>> {
    let valid_ext = archive_path
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case(PLUGIN_PACKAGE_EXTENSION));
    if !valid_ext {
        return Err(Error::Config(format!(
            "plugin package must use .{PLUGIN_PACKAGE_EXTENSION} extension"
        )));
    }
    let metadata = fs::symlink_metadata(archive_path)?;
    if !metadata.file_type().is_file() {
        return Err(Error::Config(
            "plugin package path must reference a regular file".into(),
        ));
    }
    if metadata.len() > MAX_ARCHIVE_BYTES {
        return Err(Error::Config("plugin package archive is too large".into()));
    }
    let mut bytes = Vec::new();
    fs::File::open(archive_path)?
        .take(MAX_ARCHIVE_BYTES + 1)
        .read_to_end(&mut bytes)?;
    if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > MAX_ARCHIVE_BYTES {
        return Err(Error::Config("plugin package archive is too large".into()));
    }
    Ok(bytes)
}

pub(crate) fn preview_archive_path(
    plugins_dir: &Path,
    archive_path: &Path,
) -> Result<PackagePreview> {
    let bytes = read_archive_file(archive_path)?;
    let archive_sha256 = sha256_hex(&bytes);
    let validated = extract_and_validate_archive(&bytes)?;
    let target_dir = plugins_dir.join(&validated.manifest.id);
    let is_update = target_dir.exists();
    let existing_manifest: Option<PluginManifest> = if is_update {
        fs::read(target_dir.join("plugin.json"))
            .ok()
            .and_then(|raw| serde_json::from_slice::<PluginManifest>(&raw).ok())
    } else {
        None
    };
    let fingerprint = validated.manifest.permission_fingerprint();
    let empty = manifest::PermissionFingerprint {
        network: BTreeSet::new(),
        methods: BTreeSet::new(),
        resource_origin: false,
        digest: String::new(),
    };
    let diff = Some(existing_manifest.as_ref().map_or_else(
        || manifest::diff_permissions(&empty, &fingerprint),
        |old| old.permission_diff(&validated.manifest),
    ));
    let has_retained_data = !is_update
        && has_retained_files(&plugins_dir.join(RETAINED_DIR).join(&validated.manifest.id));
    Ok(PackagePreview {
        manifest: validated.manifest,
        is_update,
        has_retained_data,
        fingerprint,
        diff,
        archive_sha256,
    })
}

#[cfg(test)]
pub(crate) fn install_archive_path(
    plugins_dir: &Path,
    archive_path: &Path,
    restore: RestoreRetained,
    expected_sha256: Option<&str>,
) -> Result<InstallOutcome> {
    let staged = stage_archive_path(plugins_dir, archive_path, restore, expected_sha256)?;
    commit_staged_install(plugins_dir, staged)
}

pub(crate) fn stage_archive_path(
    plugins_dir: &Path,
    archive_path: &Path,
    restore: RestoreRetained,
    expected_sha256: Option<&str>,
) -> Result<StagedInstall> {
    let bytes = read_archive_file(archive_path)?;
    if let Some(expected) = expected_sha256 {
        let actual = sha256_hex(&bytes);
        if actual != expected {
            return Err(Error::Config(
                "package_changed: archive contents changed after preview".into(),
            ));
        }
    }
    stage_archive_bytes(plugins_dir, &bytes, PluginOrigin::UserInstalled, restore)
}

pub(crate) fn stage_bundled_plugin(plugins_dir: &Path, plugin_id: &str) -> Result<StagedInstall> {
    manifest::validate_plugin_id(plugin_id)?;
    let bundled = BUNDLED_PLUGINS
        .iter()
        .find(|item| item.id == plugin_id)
        .ok_or_else(|| Error::NotFound(format!("bundled plugin {plugin_id}")))?;
    stage_archive_bytes(
        plugins_dir,
        bundled.archive,
        PluginOrigin::Bundled,
        RestoreRetained::Restore,
    )
}

pub(crate) fn uninstall_plugin(
    plugins_dir: &Path,
    plugin_id: &str,
    action: RetainedAction,
) -> Result<()> {
    manifest::validate_plugin_id(plugin_id)?;
    ensure_dir(plugins_dir)?;
    let mut state = load_state(plugins_dir)?;
    let target_dir = plugins_dir.join(plugin_id);
    let retained_dir = plugins_dir.join(RETAINED_DIR).join(plugin_id);
    let existed_on_disk = target_dir.exists();
    let existed_in_state = state.plugins.get(plugin_id).cloned();
    if !existed_on_disk && existed_in_state.is_none() {
        return Err(Error::NotFound(format!("plugin {plugin_id}")));
    }

    match action {
        RetainedAction::Keep => {
            if existed_on_disk {
                let package_files: HashSet<&str> = existed_in_state
                    .as_ref()
                    .map(|record| record.package_files.iter().map(String::as_str).collect())
                    .unwrap_or_default();
                let temp_retained = plugins_dir
                    .join(RETAINED_DIR)
                    .join(format!(".keep-{plugin_id}-{}", Uuid::new_v4()));
                let mut temp_guard = StagingGuard::new(temp_retained.clone());
                preserve_non_package_files(
                    &target_dir,
                    &temp_retained,
                    &package_files,
                    &BTreeMap::new(),
                )?;
                if has_retained_files(&temp_retained) {
                    let swap = plugins_dir
                        .join(RETAINED_DIR)
                        .join(format!(".swap-{plugin_id}-{}", Uuid::new_v4()));
                    if let Some(parent) = retained_dir.parent() {
                        ensure_dir(parent)?;
                    }
                    if retained_dir.exists() {
                        fs::rename(&retained_dir, &swap)?;
                    }
                    if let Err(error) = fs::rename(&temp_retained, &retained_dir) {
                        if swap.exists() {
                            let _ = fs::rename(&swap, &retained_dir);
                        }
                        return Err(error.into());
                    }
                    temp_guard.disarm();
                    if swap.exists() {
                        let _ = fs::remove_dir_all(&swap);
                    }
                }
            }
        }
        RetainedAction::Remove => {
            if retained_dir.exists() {
                fs::remove_dir_all(&retained_dir)?;
            }
        }
    }

    state.plugins.remove(plugin_id);
    if existed_on_disk {
        fs::remove_dir_all(&target_dir)?;
    }
    save_state(plugins_dir, &state)
}

pub(crate) fn install_archive_bytes(
    plugins_dir: &Path,
    archive_bytes: &[u8],
    origin: PluginOrigin,
) -> Result<InstallOutcome> {
    let staged = stage_archive_bytes(plugins_dir, archive_bytes, origin, RestoreRetained::Restore)?;
    commit_staged_install(plugins_dir, staged)
}

pub(crate) fn stage_archive_bytes(
    plugins_dir: &Path,
    archive_bytes: &[u8],
    origin: PluginOrigin,
    restore: RestoreRetained,
) -> Result<StagedInstall> {
    ensure_dir(plugins_dir)?;
    if u64::try_from(archive_bytes.len()).unwrap_or(u64::MAX) > MAX_ARCHIVE_BYTES {
        return Err(Error::Config("plugin package archive is too large".into()));
    }
    let validated = extract_and_validate_archive(archive_bytes)?;
    manifest::validate_plugin_id(&validated.manifest.id)?;

    let staging_root = plugins_dir.join(STAGING_DIR);
    ensure_dir(&staging_root)?;
    let stage_dir = staging_root.join(format!("{}-{}", validated.manifest.id, Uuid::new_v4()));
    ensure_dir(&stage_dir)?;
    let stage_guard = StagingGuard::new(stage_dir.clone());
    write_package_files(&stage_dir, &validated.files)?;
    write_package_files_marker(&stage_dir, validated.files.keys())?;

    let target_dir = plugins_dir.join(&validated.manifest.id);
    let updated = target_dir.exists();
    let backup_dir =
        plugins_dir
            .join(BACKUP_DIR)
            .join(format!("{}-{}", validated.manifest.id, Uuid::new_v4()));
    let retained_dir = plugins_dir.join(RETAINED_DIR).join(&validated.manifest.id);
    Ok(StagedInstall {
        plugin_id: validated.manifest.id.clone(),
        origin,
        restore,
        updated,
        target_dir,
        stage_dir,
        backup_dir,
        retained_dir,
        files: validated.files,
        manifest: validated.manifest,
        stage_guard,
    })
}

pub(crate) fn commit_staged_install(
    plugins_dir: &Path,
    staged: StagedInstall,
) -> Result<InstallOutcome> {
    let StagedInstall {
        plugin_id,
        origin,
        restore,
        updated,
        target_dir,
        stage_dir,
        backup_dir,
        retained_dir,
        files,
        manifest,
        mut stage_guard,
    } = staged;
    let mut state = load_state(plugins_dir)?;

    if updated {
        let old_files: HashSet<&str> = state
            .plugins
            .get(&plugin_id)
            .map(|record| record.package_files.iter().map(String::as_str).collect())
            .unwrap_or_default();
        preserve_non_package_files(&target_dir, &stage_dir, &old_files, &files)?;
        let backup_parent = plugins_dir.join(BACKUP_DIR);
        ensure_dir(&backup_parent)?;
        if backup_dir.exists() {
            fs::remove_dir_all(&backup_dir)?;
        }
        fs::rename(&target_dir, &backup_dir)?;
    } else if restore == RestoreRetained::Restore && retained_dir.exists() {
        preserve_non_package_files(&retained_dir, &stage_dir, &HashSet::new(), &files)?;
    }

    if let Err(error) = fs::rename(&stage_dir, &target_dir) {
        if updated && backup_dir.exists() {
            let _ = fs::rename(&backup_dir, &target_dir);
        }
        return Err(error.into());
    }
    stage_guard.disarm();

    let file_hashes = files
        .iter()
        .map(|(path, bytes)| (path.clone(), sha256_hex(bytes)))
        .collect();
    let package_files = files.keys().cloned().collect();
    state.plugins.insert(
        plugin_id.clone(),
        InstalledPackageRecord {
            origin,
            package_files,
            file_hashes,
            installed_version: Some(manifest.version.clone()),
        },
    );
    if origin == PluginOrigin::Bundled {
        state.bundled_seeded.insert(plugin_id);
    }

    if let Err(error) = save_state(plugins_dir, &state) {
        let _ = fs::remove_dir_all(&target_dir);
        if updated && backup_dir.exists() {
            let _ = fs::rename(&backup_dir, &target_dir);
        }
        return Err(error);
    }

    if updated && backup_dir.exists() {
        let _ = fs::remove_dir_all(&backup_dir);
    }
    if !updated && retained_dir.exists() {
        let _ = fs::remove_dir_all(&retained_dir);
    }

    Ok(InstallOutcome {
        manifest,
        origin,
        updated,
    })
}

pub(crate) fn inspect_installed(
    plugins_dir: &Path,
    state: &InstallStateFile,
    manifest: &PluginManifest,
) -> InstalledMetadata {
    let bundled = BUNDLED_PLUGINS.iter().find(|item| item.id == manifest.id);
    let expected_hashes = bundled.and_then(|item| item.hashes_for(&manifest.version));
    inspect_installed_with(
        plugins_dir,
        state,
        manifest,
        bundled.map(|item| item.version),
        expected_hashes,
    )
}

fn inspect_installed_with(
    plugins_dir: &Path,
    state: &InstallStateFile,
    manifest: &PluginManifest,
    latest_bundled_version: Option<&str>,
    expected_hashes: Option<&[(&str, &str)]>,
) -> InstalledMetadata {
    let record = state.plugins.get(&manifest.id);

    let (origin, unverified) = match record.map(|entry| entry.origin) {
        Some(PluginOrigin::Bundled) => {
            if latest_bundled_version.is_some() {
                let pkg_dir = plugins_dir.join(&manifest.id);
                let verified = expected_hashes
                    .is_some_and(|hashes| verify_package_hashes(&pkg_dir, hashes.iter().copied()));
                if verified {
                    (PluginOrigin::Bundled, false)
                } else {
                    (PluginOrigin::UserInstalled, true)
                }
            } else {
                (PluginOrigin::UserInstalled, true)
            }
        }
        _ => (PluginOrigin::UserInstalled, false),
    };

    let bundled_update_version = latest_bundled_version
        .filter(|_version| !unverified && origin == PluginOrigin::Bundled)
        .filter(|version| manifest::version_gt(version, &manifest.version))
        .map(str::to_owned);

    InstalledMetadata {
        origin,
        unverified,
        bundled_update_version,
    }
}

pub(crate) fn load_state(plugins_dir: &Path) -> Result<InstallStateFile> {
    let path = plugins_dir.join(STATE_FILE);
    match fs::read(&path) {
        Ok(bytes) => Ok(serde_json::from_slice(&bytes)?),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(InstallStateFile::default()),
        Err(error) => Err(error.into()),
    }
}

fn save_state(plugins_dir: &Path, state: &InstallStateFile) -> Result<()> {
    let path = plugins_dir.join(STATE_FILE);
    let temp = plugins_dir.join(format!(".state-{}.tmp", Uuid::new_v4()));
    let bytes = serde_json::to_vec_pretty(state)?;
    let mut file = fs::File::create(&temp)?;
    file.write_all(&bytes)?;
    file.sync_all()?;
    fs::rename(&temp, &path)?;
    Ok(())
}

fn seed_bundled_plugins(plugins_dir: &Path, state: &mut InstallStateFile) -> Result<()> {
    let mut dirty = false;
    for bundled in BUNDLED_PLUGINS {
        if state.bundled_seeded.contains(bundled.id) {
            continue;
        }
        let target = plugins_dir.join(bundled.id);
        if target.exists() {
            state.bundled_seeded.insert(bundled.id.to_owned());
            dirty = true;
            continue;
        }
        install_archive_bytes(plugins_dir, bundled.archive, PluginOrigin::Bundled)?;
        *state = load_state(plugins_dir)?;
        if state.bundled_seeded.insert(bundled.id.to_owned()) {
            dirty = true;
        }
    }
    if dirty {
        save_state(plugins_dir, state)?;
    }
    Ok(())
}

fn backup_plugin_id(name: &str) -> String {
    const UUID_LEN: usize = 36;
    if name.len() > UUID_LEN + 1 {
        let split = name.len() - UUID_LEN - 1;
        if name.as_bytes()[split] == b'-' && Uuid::parse_str(&name[split + 1..]).is_ok() {
            return name[..split].to_owned();
        }
    }
    name.to_owned()
}

fn recover_pending_operations(plugins_dir: &Path) {
    let staging_dir = plugins_dir.join(STAGING_DIR);
    if staging_dir.exists()
        && let Ok(entries) = fs::read_dir(&staging_dir)
    {
        for entry in entries.flatten() {
            let _ = fs::remove_dir_all(entry.path());
        }
    }
    let backup_dir = plugins_dir.join(BACKUP_DIR);
    if backup_dir.exists()
        && let Ok(entries) = fs::read_dir(&backup_dir)
    {
        for entry in entries.flatten() {
            let name = entry.file_name();
            let backup_path = entry.path();
            let plugin_id = backup_plugin_id(&name.to_string_lossy());
            let target_path = plugins_dir.join(&plugin_id);
            if target_path.exists() {
                let _ = fs::remove_dir_all(&backup_path);
            } else if let Err(error) = fs::rename(&backup_path, &target_path) {
                tracing::warn!(%error, plugin = %plugin_id, "failed to restore backup plugin directory");
            }
        }
    }
    let retained_dir = plugins_dir.join(RETAINED_DIR);
    if retained_dir.exists()
        && let Ok(entries) = fs::read_dir(&retained_dir)
    {
        for entry in entries.flatten() {
            let name = entry.file_name();
            let Some(name) = name.to_str() else {
                continue;
            };
            if name.starts_with(".keep-") || name.starts_with(".swap-") {
                let _ = fs::remove_dir_all(entry.path());
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ArchiveEntryKind {
    File,
    Directory,
}

struct ValidatedArchive {
    manifest: PluginManifest,
    files: BTreeMap<String, Vec<u8>>,
}

struct ExtractedArchive {
    files: BTreeMap<String, Vec<u8>>,
    dirs: HashSet<String>,
}

fn extract_and_validate_archive(archive_bytes: &[u8]) -> Result<ValidatedArchive> {
    let extracted = extract_archive_files(archive_bytes)?;
    validate_extracted_package(extracted)
}

fn extract_archive_files(archive_bytes: &[u8]) -> Result<ExtractedArchive> {
    let mut archive = ZipArchive::new(Cursor::new(archive_bytes))
        .map_err(|error| Error::Config(format!("invalid .byokplugin archive: {error}")))?;
    if archive.len() > MAX_ZIP_ENTRIES {
        return Err(Error::Config(
            "plugin archive exceeds maximum entry count".into(),
        ));
    }

    let mut files = BTreeMap::new();
    let mut dirs = HashSet::new();
    let mut seen_lower = HashSet::new();
    let mut total_bytes: u64 = 0;

    for index in 0..archive.len() {
        let mut entry = archive
            .by_index(index)
            .map_err(|error| Error::Config(format!("invalid .byokplugin entry: {error}")))?;
        let kind = if entry.is_dir() {
            ArchiveEntryKind::Directory
        } else {
            ArchiveEntryKind::File
        };
        validate_zip_entry_header(&entry, kind)?;

        let entry_name = entry
            .name()
            .map_err(|error| Error::Config(format!("invalid .byokplugin entry name: {error}")))?
            .into_owned();
        let normalized = normalize_archive_entry_path(&entry_name, kind)?;
        if !seen_lower.insert(crate::plugins::plugin_fs::fold_path_key(&normalized)) {
            return Err(Error::Config(format!(
                "case-colliding path in .byokplugin: {normalized}"
            )));
        }
        if kind == ArchiveEntryKind::Directory {
            dirs.insert(normalized);
            continue;
        }
        if let Some(parent) = Path::new(&normalized).parent() {
            let mut prefix = PathBuf::new();
            for part in parent.components() {
                prefix.push(part);
                dirs.insert(prefix.to_string_lossy().replace('\\', "/"));
            }
        }
        if Path::new(&normalized)
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("nshc"))
        {
            return Err(Error::Config(
                "precompiled .nshc bytecode is forbidden in .byokplugin".into(),
            ));
        }
        if entry.size() > MAX_ENTRY_BYTES {
            return Err(Error::Config(format!(
                "plugin entry '{normalized}' exceeds size limit"
            )));
        }

        let mut content = Vec::new();
        (&mut entry)
            .take(MAX_ENTRY_BYTES + 1)
            .read_to_end(&mut content)?;
        let actual_size = u64::try_from(content.len()).unwrap_or(u64::MAX);
        if actual_size > MAX_ENTRY_BYTES {
            return Err(Error::Config(format!(
                "plugin entry '{normalized}' exceeds uncompressed size limit"
            )));
        }
        total_bytes = total_bytes.saturating_add(actual_size);
        if total_bytes > MAX_TOTAL_BYTES {
            return Err(Error::Config(
                "plugin archive exceeds total uncompressed size limit".into(),
            ));
        }
        files.insert(normalized, content);
    }

    Ok(ExtractedArchive { files, dirs })
}

fn validate_zip_entry_header(
    entry: &zip::read::ZipFile<'_, Cursor<&[u8]>>,
    kind: ArchiveEntryKind,
) -> Result<()> {
    if entry.encrypted() {
        return Err(Error::Config(
            "encrypted entries are not supported in .byokplugin".into(),
        ));
    }
    if !matches!(
        entry.compression(),
        CompressionMethod::Stored | CompressionMethod::Deflated
    ) {
        return Err(Error::Config(format!(
            "unsupported compression method in .byokplugin: {:?}",
            entry.compression()
        )));
    }
    if entry.is_symlink() {
        return Err(Error::Config(
            "symlinks are forbidden in .byokplugin archives".into(),
        ));
    }
    if let Some(mode) = entry.unix_mode() {
        let file_type = mode & 0o170_000;
        if file_type != 0 {
            let allowed = match kind {
                ArchiveEntryKind::Directory => 0o040_000,
                ArchiveEntryKind::File => 0o100_000,
            };
            if file_type != allowed {
                return Err(Error::Config(
                    "special filesystem entries are forbidden in .byokplugin archives".into(),
                ));
            }
        }
    }
    Ok(())
}

fn validate_extracted_package(extracted: ExtractedArchive) -> Result<ValidatedArchive> {
    let ExtractedArchive { files, dirs } = extracted;
    let manifest_bytes = files
        .get("plugin.json")
        .ok_or_else(|| Error::Config("plugin archive missing root plugin.json".into()))?;
    let mut manifest: PluginManifest = serde_json::from_slice(manifest_bytes)
        .map_err(|error| Error::Config(format!("invalid plugin.json: {error}")))?;
    manifest.validate()?;

    if let Some(entry_bytes) = files.get(&manifest.entry) {
        if std::str::from_utf8(entry_bytes).is_err() {
            return Err(Error::Config(
                "plugin entry module must be valid UTF-8".into(),
            ));
        }
    } else {
        return Err(Error::Config(format!(
            "plugin entry '{}' not found in archive",
            manifest.entry
        )));
    }

    if let Some(ui_entry) = manifest.ui_entry() {
        let ui_bytes = files.get(ui_entry).ok_or_else(|| {
            Error::Config(format!("plugin ui.entry '{ui_entry}' not found in archive"))
        })?;
        if std::str::from_utf8(ui_bytes).is_err() {
            return Err(Error::Config(
                "plugin ui.entry module must be valid UTF-8".into(),
            ));
        }
    }
    if let Some(assets_dir) = manifest.ui_assets_dir()
        && !dirs.contains(assets_dir)
    {
        return Err(Error::Config(format!(
            "plugin ui.assetsDir '{assets_dir}' directory not found in archive"
        )));
    }

    for (rel, bytes) in &files {
        if Path::new(rel)
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("js"))
            && std::str::from_utf8(bytes).is_err()
        {
            return Err(Error::Config(format!(
                "plugin JS module '{rel}' must be valid UTF-8"
            )));
        }
    }

    let icon_bytes = files.get(&manifest.icon).ok_or_else(|| {
        Error::Config(format!(
            "plugin icon '{}' not found in archive",
            manifest.icon
        ))
    })?;
    manifest::icon_data_url(&manifest.icon, icon_bytes)?;

    Ok(ValidatedArchive { manifest, files })
}

fn normalize_archive_entry_path(raw: &str, kind: ArchiveEntryKind) -> Result<String> {
    let trimmed = match kind {
        ArchiveEntryKind::Directory => raw.strip_suffix('/').unwrap_or(raw),
        ArchiveEntryKind::File => raw,
    };
    if !manifest::is_safe_relative_path(trimmed) {
        return Err(Error::Config(format!(
            "unsafe path in .byokplugin archive: {raw}"
        )));
    }
    Ok(trimmed.to_owned())
}

fn write_package_files(stage_dir: &Path, files: &BTreeMap<String, Vec<u8>>) -> Result<()> {
    for (rel, bytes) in files {
        let dest = stage_dir.join(rel);
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut file = fs::File::create(&dest)?;
        file.write_all(bytes)?;
        file.sync_all()?;
    }
    Ok(())
}

fn write_package_files_marker<'a>(
    stage_dir: &Path,
    files: impl IntoIterator<Item = &'a String>,
) -> Result<()> {
    let list: Vec<&String> = files.into_iter().collect();
    let bytes = serde_json::to_vec(&list)?;
    let dest = stage_dir.join(PACKAGE_FILES_MARKER);
    let mut file = fs::File::create(&dest)?;
    file.write_all(&bytes)?;
    file.sync_all()?;
    Ok(())
}

fn preserve_non_package_files(
    old_dir: &Path,
    stage_dir: &Path,
    old_package_files: &HashSet<&str>,
    new_package_files: &BTreeMap<String, Vec<u8>>,
) -> Result<()> {
    copy_non_package_tree(
        old_dir,
        old_dir,
        stage_dir,
        old_package_files,
        new_package_files,
    )
}

fn copy_non_package_tree(
    root: &Path,
    current: &Path,
    stage_dir: &Path,
    old_package_files: &HashSet<&str>,
    new_package_files: &BTreeMap<String, Vec<u8>>,
) -> Result<()> {
    for entry in fs::read_dir(current)? {
        let entry = entry?;
        let path = entry.path();
        let meta = fs::symlink_metadata(&path)?;
        if meta.file_type().is_symlink() {
            continue;
        }
        let rel = path
            .strip_prefix(root)
            .map_err(|_| Error::Storage("non-package walk escaped plugin directory".into()))?
            .to_string_lossy()
            .replace('\\', "/");
        if meta.file_type().is_dir() {
            copy_non_package_tree(root, &path, stage_dir, old_package_files, new_package_files)?;
        } else if meta.file_type().is_file()
            && !old_package_files.contains(rel.as_str())
            && !new_package_files.contains_key(&rel)
        {
            let dest = stage_dir.join(&rel);
            if let Some(parent) = dest.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::copy(&path, &dest)?;
        }
    }
    Ok(())
}

fn has_retained_files(dir: &Path) -> bool {
    let Ok(entries) = fs::read_dir(dir) else {
        return false;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.file_type().is_symlink() {
            continue;
        }
        if meta.file_type().is_file() || (meta.file_type().is_dir() && has_retained_files(&path)) {
            return true;
        }
    }
    false
}

fn verify_package_hashes<'a>(
    package_dir: &Path,
    expected: impl IntoIterator<Item = (&'a str, &'a str)>,
) -> bool {
    let mut expected_paths = HashSet::new();
    for (rel, digest) in expected {
        if !manifest::is_safe_relative_path(rel) {
            return false;
        }
        expected_paths.insert(rel.to_owned());
        let Some(bytes) = read_regular_package_file(package_dir, rel) else {
            return false;
        };
        if sha256_hex(&bytes) != digest {
            return false;
        }
    }
    let mut actual_package_files = Vec::new();
    if collect_relative_files(package_dir, package_dir, &mut actual_package_files).is_err() {
        return false;
    }
    for rel in actual_package_files {
        let is_code_or_manifest = rel == "plugin.json"
            || Path::new(&rel)
                .extension()
                .and_then(|ext| ext.to_str())
                .is_some_and(|ext| ext.eq_ignore_ascii_case("js"));
        if is_code_or_manifest && !expected_paths.contains(&rel) {
            return false;
        }
    }
    true
}

fn read_regular_package_file(package_dir: &Path, rel: &str) -> Option<Vec<u8>> {
    let mut cursor = package_dir.to_path_buf();
    for part in rel.split('/') {
        cursor.push(part);
        let meta = fs::symlink_metadata(&cursor).ok()?;
        if meta.file_type().is_symlink() {
            return None;
        }
    }
    let meta = fs::symlink_metadata(&cursor).ok()?;
    if !meta.file_type().is_file() || meta.len() > MAX_ENTRY_BYTES {
        return None;
    }
    fs::read(&cursor).ok()
}

fn collect_relative_files(root: &Path, current: &Path, out: &mut Vec<String>) -> io::Result<()> {
    for entry in fs::read_dir(current)? {
        let entry = entry?;
        let path = entry.path();
        let meta = fs::symlink_metadata(&path)?;
        if meta.file_type().is_symlink() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "symlink inside package",
            ));
        }
        if meta.file_type().is_dir() {
            collect_relative_files(root, &path, out)?;
        } else if meta.file_type().is_file() {
            let rel = path
                .strip_prefix(root)
                .map_err(|_| io::Error::other("path escape"))?
                .to_string_lossy()
                .replace('\\', "/");
            out.push(rel);
        }
    }
    Ok(())
}

fn ensure_dir(dir: &Path) -> io::Result<()> {
    fs::create_dir_all(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

fn sha256_hex(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

#[cfg(test)]
mod tests {
    use super::*;
    use zip::{ZipWriter, write::SimpleFileOptions};

    const VALID_SVG: &[u8] =
        br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"></svg>"#;

    fn build_zip(entries: &[(&str, &[u8], SimpleFileOptions)]) -> Vec<u8> {
        let mut cursor = Cursor::new(Vec::new());
        {
            let mut writer = ZipWriter::new(&mut cursor);
            for (name, bytes, opts) in entries {
                writer.start_file(*name, *opts).unwrap();
                writer.write_all(bytes).unwrap();
            }
            writer.finish().unwrap();
        }
        cursor.into_inner()
    }

    fn base_manifest(version: &str, min_app: Option<&str>) -> Vec<u8> {
        let mut value = serde_json::json!({
            "apiVersion": 1,
            "id": "dev.cursorbyoknext.plugins.sample",
            "name": "Sample",
            "version": version,
            "icon": "assets/icon.svg",
            "entry": "main.js",
            "permissions": { "network": [], "resourceOrigin": false }
        });
        if let Some(min_app) = min_app {
            value["minAppVersion"] = serde_json::json!(min_app);
        }
        serde_json::to_vec(&value).unwrap()
    }

    #[test]
    fn rejects_bad_container_headers_and_metadata() {
        let temp = tempfile::tempdir().unwrap();
        let plugins_dir = temp.path().join("plugins");
        let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
        let valid_manifest = base_manifest("0.1.0", None);

        let wrong_ext = temp.path().join("bad.zip");
        fs::write(&wrong_ext, b"not-a-plugin").unwrap();
        assert!(
            install_archive_path(&plugins_dir, &wrong_ext, RestoreRetained::Restore, None).is_err()
        );

        let missing_manifest = build_zip(&[("main.js", b"export default {};", opts)]);
        assert!(
            install_archive_bytes(&plugins_dir, &missing_manifest, PluginOrigin::UserInstalled)
                .is_err()
        );

        let incompatible = build_zip(&[
            (
                "plugin.json",
                &base_manifest("0.1.0", Some("999.0.0")),
                opts,
            ),
            ("assets/icon.svg", VALID_SVG, opts),
            ("main.js", b"export default {};", opts),
        ]);
        assert!(
            install_archive_bytes(&plugins_dir, &incompatible, PluginOrigin::UserInstalled)
                .is_err()
        );

        let mut encrypted = build_zip(&[
            ("plugin.json", &valid_manifest, opts),
            ("assets/icon.svg", VALID_SVG, opts),
            ("main.js", b"export default {};", opts),
        ]);
        encrypted[6] |= 0x01;
        let cd_pos = encrypted
            .windows(4)
            .position(|w| w == b"PK\x01\x02")
            .unwrap();
        encrypted[cd_pos + 8] |= 0x01;
        assert!(
            install_archive_bytes(&plugins_dir, &encrypted, PluginOrigin::UserInstalled).is_err()
        );

        let mut unsupported_method = build_zip(&[
            ("plugin.json", &valid_manifest, opts),
            ("assets/icon.svg", VALID_SVG, opts),
            ("main.js", b"export default {};", opts),
        ]);
        let cd_pos = unsupported_method
            .windows(4)
            .position(|w| w == b"PK\x01\x02")
            .unwrap();
        unsupported_method[cd_pos + 10] = 99;
        unsupported_method[8] = 99;
        assert!(
            install_archive_bytes(
                &plugins_dir,
                &unsupported_method,
                PluginOrigin::UserInstalled
            )
            .is_err()
        );

        assert!(
            !plugins_dir
                .join("dev.cursorbyoknext.plugins.sample")
                .exists()
        );
    }

    #[test]
    fn rejects_traversal_symlinks_bytecode_and_bombs() {
        let temp = tempfile::tempdir().unwrap();
        let plugins_dir = temp.path().join("plugins");
        let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
        let valid_manifest = base_manifest("0.1.0", None);

        let has_nshc = build_zip(&[
            ("plugin.json", &valid_manifest, opts),
            ("assets/icon.svg", VALID_SVG, opts),
            ("main.js", b"export default {};", opts),
            ("ui/bundle.nshc", b"\x00bytecode", opts),
        ]);
        assert!(
            install_archive_bytes(&plugins_dir, &has_nshc, PluginOrigin::UserInstalled).is_err()
        );

        let case_collision = build_zip(&[
            ("plugin.json", &valid_manifest, opts),
            ("assets/icon.svg", VALID_SVG, opts),
            ("main.js", b"export default {};", opts),
            ("Main.js", b"export default {};", opts),
        ]);
        assert!(
            install_archive_bytes(&plugins_dir, &case_collision, PluginOrigin::UserInstalled)
                .is_err()
        );

        let mut symlink_cursor = Cursor::new(Vec::new());
        {
            let mut writer = ZipWriter::new(&mut symlink_cursor);
            writer.start_file("plugin.json", opts).unwrap();
            writer.write_all(&valid_manifest).unwrap();
            writer.start_file("assets/icon.svg", opts).unwrap();
            writer.write_all(VALID_SVG).unwrap();
            writer.start_file("main.js", opts).unwrap();
            writer.write_all(b"export default {};").unwrap();
            writer
                .add_symlink("link.js", "../outside.js", opts)
                .unwrap();
            writer.finish().unwrap();
        }
        assert!(
            install_archive_bytes(
                &plugins_dir,
                &symlink_cursor.into_inner(),
                PluginOrigin::UserInstalled
            )
            .is_err()
        );

        assert!(normalize_archive_entry_path("../escape.js", ArchiveEntryKind::File).is_err());
        assert!(normalize_archive_entry_path("/etc/passwd", ArchiveEntryKind::File).is_err());
        assert!(normalize_archive_entry_path("C:\\evil.js", ArchiveEntryKind::File).is_err());

        let missing_ui = build_zip(&[
            (
                "plugin.json",
                serde_json::json!({
                    "apiVersion": 1,
                    "id": "dev.cursorbyoknext.plugins.sample",
                    "name": "Sample",
                    "version": "0.1.0",
                    "icon": "assets/icon.svg",
                    "entry": "main.js",
                    "ui": {
                        "entry": "ui/bundle.js",
                        "assetsDir": "ui/assets",
                        "views": [{ "id": "main", "displayName": "Main" }]
                    }
                })
                .to_string()
                .as_bytes(),
                opts,
            ),
            ("assets/icon.svg", VALID_SVG, opts),
            ("main.js", b"export default {};", opts),
        ]);
        assert!(
            install_archive_bytes(&plugins_dir, &missing_ui, PluginOrigin::UserInstalled).is_err()
        );

        let big = vec![b' '; usize::try_from(MAX_ENTRY_BYTES + 16).unwrap()];
        let deflated = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
        let zip_bomb = build_zip(&[
            ("plugin.json", &valid_manifest, deflated),
            ("assets/icon.svg", VALID_SVG, deflated),
            ("main.js", b"export default {};", deflated),
            ("big.txt", &big, deflated),
        ]);
        assert!(
            install_archive_bytes(&plugins_dir, &zip_bomb, PluginOrigin::UserInstalled).is_err()
        );

        assert!(
            !plugins_dir
                .join("dev.cursorbyoknext.plugins.sample")
                .exists()
        );
        if plugins_dir.join(STAGING_DIR).exists() {
            assert_eq!(
                fs::read_dir(plugins_dir.join(STAGING_DIR)).unwrap().count(),
                0
            );
        }
    }

    #[test]
    fn atomic_update_preserves_non_package_files_and_crash_recovery_restores_backup() {
        let temp = tempfile::tempdir().unwrap();
        let plugins_dir = temp.path().join("plugins");
        let opts = SimpleFileOptions::default();

        let v1 = build_zip(&[
            ("plugin.json", &base_manifest("0.1.0", None), opts),
            ("assets/icon.svg", VALID_SVG, opts),
            ("main.js", b"export default { v: 1 };", opts),
            ("old-only.js", b"export const oldOnly = true;", opts),
        ]);
        install_archive_bytes(&plugins_dir, &v1, PluginOrigin::UserInstalled).unwrap();

        let pkg_dir = plugins_dir.join("dev.cursorbyoknext.plugins.sample");
        fs::create_dir_all(pkg_dir.join("custom")).unwrap();
        fs::write(pkg_dir.join("custom/notes.txt"), b"keep me").unwrap();

        let v2 = build_zip(&[
            ("plugin.json", &base_manifest("0.2.0", None), opts),
            ("assets/icon.svg", VALID_SVG, opts),
            ("main.js", b"export default { v: 2 };", opts),
        ]);
        let outcome =
            install_archive_bytes(&plugins_dir, &v2, PluginOrigin::UserInstalled).unwrap();
        assert!(outcome.updated);
        assert!(!pkg_dir.join("old-only.js").exists());
        assert_eq!(
            fs::read(pkg_dir.join("custom/notes.txt")).unwrap(),
            b"keep me"
        );

        // Simulate crash between moving pkg_dir -> .backup and moving .staging -> pkg_dir.
        let backup = plugins_dir.join(BACKUP_DIR).join(format!(
            "dev.cursorbyoknext.plugins.sample-{}",
            Uuid::new_v4()
        ));
        let leftover_staging = plugins_dir.join(STAGING_DIR).join("stale-stage");
        fs::create_dir_all(backup.parent().unwrap()).unwrap();
        fs::create_dir_all(&leftover_staging).unwrap();
        fs::rename(&pkg_dir, &backup).unwrap();

        prepare_plugins_dir(&plugins_dir).unwrap();
        assert!(pkg_dir.join("plugin.json").is_file());
        assert!(!leftover_staging.exists());
        assert!(!backup.exists());
    }

    #[test]
    fn uninstall_keeps_non_package_data_and_reinstall_can_restore_or_discard() {
        let temp = tempfile::tempdir().unwrap();
        let plugins_dir = temp.path().join("plugins");
        let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
        let archive_bytes = build_zip(&[
            ("plugin.json", &base_manifest("0.1.0", None), opts),
            ("assets/icon.svg", VALID_SVG, opts),
            ("main.js", b"export default { v: 1 };", opts),
        ]);
        let archive_path = temp.path().join("sample.byokplugin");
        fs::write(&archive_path, &archive_bytes).unwrap();

        install_archive_path(&plugins_dir, &archive_path, RestoreRetained::Discard, None).unwrap();
        let pkg_dir = plugins_dir.join("dev.cursorbyoknext.plugins.sample");
        fs::create_dir_all(pkg_dir.join("state")).unwrap();
        fs::write(pkg_dir.join("state/prefs.json"), br#"{"theme":"warm"}"#).unwrap();

        uninstall_plugin(
            &plugins_dir,
            "dev.cursorbyoknext.plugins.sample",
            RetainedAction::Keep,
        )
        .unwrap();
        assert!(!pkg_dir.exists());

        let preview = preview_archive_path(&plugins_dir, &archive_path).unwrap();
        assert!(!preview.is_update);
        assert!(preview.has_retained_data);

        install_archive_path(
            &plugins_dir,
            &archive_path,
            RestoreRetained::Restore,
            Some(&preview.archive_sha256),
        )
        .unwrap();
        assert_eq!(
            fs::read_to_string(pkg_dir.join("state/prefs.json")).unwrap(),
            r#"{"theme":"warm"}"#
        );

        uninstall_plugin(
            &plugins_dir,
            "dev.cursorbyoknext.plugins.sample",
            RetainedAction::Keep,
        )
        .unwrap();
        install_archive_path(&plugins_dir, &archive_path, RestoreRetained::Discard, None).unwrap();
        assert!(!pkg_dir.join("state/prefs.json").exists());
        assert!(
            !plugins_dir
                .join(RETAINED_DIR)
                .join("dev.cursorbyoknext.plugins.sample")
                .exists()
        );
    }

    #[test]
    fn bundled_update_prompt_when_installed_bundled_version_is_older() {
        let temp = tempfile::tempdir().unwrap();
        let plugins_dir = temp.path().join("plugins");
        let state = prepare_plugins_dir(&plugins_dir).unwrap();

        let bundled = &BUNDLED_PLUGINS[0];
        assert!(
            bundled.hashes_for("0.0.1").is_none(),
            "synthetic 0.0.1 must not be kept in shipped bundled history"
        );
        let current_hashes = bundled
            .hashes_for(bundled.version)
            .expect("current bundled version must be verifiable");
        let pkg_dir = plugins_dir.join(bundled.id);
        let older_manifest_bytes = {
            let mut value: serde_json::Value =
                serde_json::from_slice(&fs::read(pkg_dir.join("plugin.json")).unwrap()).unwrap();
            value["version"] = serde_json::json!("0.0.1");
            serde_json::to_vec(&value).unwrap()
        };
        fs::write(pkg_dir.join("plugin.json"), &older_manifest_bytes).unwrap();

        let older_hash_entries: Vec<(&str, String)> = current_hashes
            .iter()
            .map(|(rel, digest)| {
                if *rel == "plugin.json" {
                    (*rel, sha256_hex(&older_manifest_bytes))
                } else {
                    (*rel, (*digest).to_owned())
                }
            })
            .collect();
        let older_hash_refs: Vec<(&str, &str)> = older_hash_entries
            .iter()
            .map(|(rel, digest)| (*rel, digest.as_str()))
            .collect();

        let mut patched_state = state;
        let record = patched_state.plugins.get_mut(bundled.id).unwrap();
        record
            .file_hashes
            .insert("plugin.json".into(), sha256_hex(&older_manifest_bytes));
        save_state(&plugins_dir, &patched_state).unwrap();

        let mut manifest: PluginManifest = serde_json::from_slice(&older_manifest_bytes).unwrap();
        manifest.validate().unwrap();
        let meta = inspect_installed_with(
            &plugins_dir,
            &patched_state,
            &manifest,
            Some("99.0.0"),
            Some(&older_hash_refs),
        );
        assert_eq!(meta.origin, PluginOrigin::Bundled);
        assert!(!meta.unverified);
        assert_eq!(meta.bundled_update_version.as_deref(), Some("99.0.0"));
    }

    #[test]
    fn bundled_history_mismatch_stays_unverified_even_when_state_hashes_match() {
        let temp = tempfile::tempdir().unwrap();
        let plugins_dir = temp.path().join("plugins");
        let state = prepare_plugins_dir(&plugins_dir).unwrap();

        let bundled = &BUNDLED_PLUGINS[0];
        let pkg_dir = plugins_dir.join(bundled.id);
        let tampered = b"export default { tampered: true };";
        fs::write(pkg_dir.join("magpie/main.js"), tampered).unwrap();

        let mut patched_state = state;
        let record = patched_state.plugins.get_mut(bundled.id).unwrap();
        record
            .file_hashes
            .insert("magpie/main.js".into(), sha256_hex(tampered));
        save_state(&plugins_dir, &patched_state).unwrap();

        let manifest_bytes = fs::read(pkg_dir.join("plugin.json")).unwrap();
        let mut manifest: PluginManifest = serde_json::from_slice(&manifest_bytes).unwrap();
        manifest.validate().unwrap();
        let meta = inspect_installed(&plugins_dir, &patched_state, &manifest);
        assert_eq!(meta.origin, PluginOrigin::UserInstalled);
        assert!(meta.unverified);
        assert!(meta.bundled_update_version.is_none());
    }
}
