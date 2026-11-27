//! Discovers and loads installed plugin packages from disk (`plugins/<id>/`).

pub(in crate::plugins) mod cache;
pub(in crate::plugins) mod install;

use std::{
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
    sync::Arc,
};

use self::install::{
    InstallOutcome, InstallStateFile, InstalledMetadata, PackagePreview, RestoreRetained,
    RetainedAction, StagedInstall,
};
use crate::plugins::{
    Error, Result,
    descriptor::{CatalogMode, PluginModuleDefinition, ValidatedProvider},
    manifest::{self, PluginManifest, PluginOrigin, validate_id},
    vm::{self, loader::Modules},
};

/// The running app's version: the same string `nsh.json` publishes, because the
/// crate version tracks the release.
const APP_VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Clone, Debug)]
pub struct PluginCatalog {
    root: PathBuf,
    #[cfg(test)]
    collector_override: Option<Modules>,
}

#[derive(Clone, Debug)]
pub(crate) struct PluginEntry {
    pub entry: String,
    pub loader: Modules,
    pub package_dir: PathBuf,
    pub readonly_paths: HashSet<String>,
    pub readonly_prefixes: Vec<String>,
    pub manifest: PluginManifest,
    /// The declaration as the plugin produced it; resources are read from here.
    pub definition: PluginModuleDefinition,
    /// The same providers, with their model source resolved. The host reads
    /// these instead of the raw `hasModels` / `catalog` / `resourceType` trio.
    pub providers: Vec<ValidatedProvider>,
    pub icon: String,
    pub origin: PluginOrigin,
    pub unverified: bool,
    pub bundled_update_version: Option<String>,
}

/// A manifest that passed validation, plus the icon and origin state the UI
/// shows before or if a worker is unavailable.
#[derive(Clone, Debug)]
pub(crate) struct LoadedManifest {
    pub manifest: PluginManifest,
    pub package_dir: PathBuf,
    pub package_files: HashSet<String>,
    pub readonly_paths: HashSet<String>,
    pub readonly_prefixes: Vec<String>,
    /// `data:` URL of the manifest's icon.
    pub icon: String,
    pub origin: PluginOrigin,
    pub unverified: bool,
    pub bundled_update_version: Option<String>,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct CatalogScan {
    pub ready: Vec<Arc<PluginEntry>>,
    pub failed: Vec<LoadedManifest>,
}

impl PluginCatalog {
    /// Opens the managed plugin package directory under the app data directory.
    ///
    /// # Errors
    ///
    /// Fails when the app data directory cannot be resolved.
    pub fn managed() -> Result<Self> {
        Ok(Self {
            root: crate::storage::data_subdir("plugins")?,
            #[cfg(test)]
            collector_override: None,
        })
    }

    #[cfg(test)]
    pub(super) fn for_test(root: &Path) -> Self {
        Self {
            root: root.join("plugins"),
            collector_override: None,
        }
    }

    #[cfg(test)]
    pub(super) fn with_collector_override(root: &Path, collector_override: Modules) -> Self {
        Self {
            root: root.join("plugins"),
            collector_override: Some(collector_override),
        }
    }

    pub(crate) async fn scan(&self) -> Result<CatalogScan> {
        let root = self.root.clone();
        let state = tokio::task::spawn_blocking(move || install::prepare_plugins_dir(&root))
            .await
            .map_err(|error| Error::Runtime(format!("plugin preparation panicked: {error}")))??;

        let dirs = list_plugin_dirs(&self.root)?;
        let mut scan = CatalogScan::default();
        for dir in dirs {
            let manifest_entry = match load_disk_manifest(&self.root, &dir, &state) {
                Ok(entry) => entry,
                Err(error) => {
                    tracing::warn!(dir = %dir.display(), %error, "skipping invalid plugin package");
                    continue;
                }
            };

            let modules = {
                #[cfg(test)]
                {
                    match &self.collector_override {
                        Some(override_loader) => override_loader.clone(),
                        None => match Modules::package(
                            &dir,
                            manifest_entry.package_files.iter().cloned(),
                        ) {
                            Ok(modules) => modules,
                            Err(error) => {
                                tracing::warn!(plugin = %manifest_entry.manifest.id, %error, "plugin directory unreadable");
                                scan.failed.push(manifest_entry);
                                continue;
                            }
                        },
                    }
                }
                #[cfg(not(test))]
                match Modules::package(&dir, manifest_entry.package_files.iter().cloned()) {
                    Ok(modules) => modules,
                    Err(error) => {
                        tracing::warn!(plugin = %manifest_entry.manifest.id, %error, "plugin directory unreadable");
                        scan.failed.push(manifest_entry);
                        continue;
                    }
                }
            };

            let definition = match vm::collect(
                modules.clone(),
                manifest_entry.manifest.entry.clone(),
            )
            .await
            {
                Ok(definition) => definition,
                Err(error) => {
                    tracing::warn!(plugin = %manifest_entry.manifest.id, %error, "plugin collector failed");
                    scan.failed.push(manifest_entry);
                    continue;
                }
            };

            let policy = if manifest_entry.manifest.has_ui_or_methods() {
                ProviderRequirement::Optional
            } else {
                ProviderRequirement::Required
            };
            let providers = match validate_definition_with_policy(
                &manifest_entry.manifest.id,
                &definition,
                policy,
            ) {
                Ok(providers) => providers,
                Err(error) => {
                    tracing::warn!(plugin = %manifest_entry.manifest.id, %error, "plugin definition failed validation");
                    scan.failed.push(manifest_entry);
                    continue;
                }
            };

            scan.ready.push(Arc::new(PluginEntry {
                entry: manifest_entry.manifest.entry.clone(),
                loader: modules,
                package_dir: manifest_entry.package_dir,
                readonly_paths: manifest_entry.readonly_paths,
                readonly_prefixes: manifest_entry.readonly_prefixes,
                manifest: manifest_entry.manifest,
                definition,
                providers,
                icon: manifest_entry.icon,
                origin: manifest_entry.origin,
                unverified: manifest_entry.unverified,
                bundled_update_version: manifest_entry.bundled_update_version,
            }));
        }
        Ok(scan)
    }

    pub(crate) async fn preview_archive(&self, archive_path: &Path) -> Result<PackagePreview> {
        let root = self.root.clone();
        let archive_path = archive_path.to_path_buf();
        tokio::task::spawn_blocking(move || install::preview_archive_path(&root, &archive_path))
            .await
            .map_err(|error| Error::Runtime(format!("plugin inspector panicked: {error}")))?
    }

    pub(crate) async fn stage_archive(
        &self,
        archive_path: &Path,
        restore: RestoreRetained,
        expected_sha256: Option<String>,
    ) -> Result<StagedInstall> {
        let root = self.root.clone();
        let archive_path = archive_path.to_path_buf();
        tokio::task::spawn_blocking(move || {
            install::stage_archive_path(&root, &archive_path, restore, expected_sha256.as_deref())
        })
        .await
        .map_err(|error| Error::Runtime(format!("plugin installer panicked: {error}")))?
    }

    pub(crate) async fn commit_staged(&self, staged: StagedInstall) -> Result<InstallOutcome> {
        let root = self.root.clone();
        tokio::task::spawn_blocking(move || install::commit_staged_install(&root, staged))
            .await
            .map_err(|error| Error::Runtime(format!("plugin installer panicked: {error}")))?
    }

    pub(crate) async fn stage_bundled(&self, plugin_id: &str) -> Result<StagedInstall> {
        let root = self.root.clone();
        let plugin_id = plugin_id.to_owned();
        tokio::task::spawn_blocking(move || install::stage_bundled_plugin(&root, &plugin_id))
            .await
            .map_err(|error| Error::Runtime(format!("plugin updater panicked: {error}")))?
    }

    pub(crate) async fn uninstall(&self, plugin_id: &str, action: RetainedAction) -> Result<()> {
        let root = self.root.clone();
        let plugin_id = plugin_id.to_owned();
        tokio::task::spawn_blocking(move || install::uninstall_plugin(&root, &plugin_id, action))
            .await
            .map_err(|error| Error::Runtime(format!("plugin uninstaller panicked: {error}")))?
    }
}

fn list_plugin_dirs(plugins_dir: &Path) -> Result<Vec<PathBuf>> {
    let mut dirs = Vec::new();
    for entry in fs::read_dir(plugins_dir)? {
        let entry = entry?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        if name.starts_with('.') || name == manifest::HOST_DATA_DIR {
            continue;
        }
        let path = entry.path();
        let meta = fs::symlink_metadata(&path)?;
        if meta.file_type().is_dir() && !meta.file_type().is_symlink() {
            dirs.push(path);
        }
    }
    dirs.sort();
    Ok(dirs)
}

fn load_disk_manifest(
    plugins_dir: &Path,
    package_dir: &Path,
    state: &InstallStateFile,
) -> Result<LoadedManifest> {
    let manifest_path = package_dir.join("plugin.json");
    let manifest_meta = fs::symlink_metadata(&manifest_path)?;
    if !manifest_meta.file_type().is_file() || manifest_meta.file_type().is_symlink() {
        return Err(Error::Config("plugin.json must be a regular file".into()));
    }
    let mut manifest: PluginManifest = serde_json::from_slice(&fs::read(&manifest_path)?)?;
    manifest.validate()?;
    require_app_version(&manifest, APP_VERSION)?;
    let dir_name = package_dir
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default();
    if dir_name != manifest.id {
        return Err(Error::Config(format!(
            "plugin directory '{dir_name}' does not match manifest id '{}'",
            manifest.id
        )));
    }
    let entry_file = read_package_asset(package_dir, &manifest.entry)?;
    if std::str::from_utf8(&entry_file).is_err() {
        return Err(Error::Config("plugin entry module must be UTF-8".into()));
    }
    if let Some(ui_entry) = manifest.ui_entry() {
        let ui_bytes = read_package_asset(package_dir, ui_entry)?;
        if std::str::from_utf8(&ui_bytes).is_err() {
            return Err(Error::Config("plugin ui.entry module must be UTF-8".into()));
        }
    }
    if let Some(assets_dir) = manifest.ui_assets_dir() {
        verify_package_dir(package_dir, assets_dir)?;
    }
    let icon_bytes = read_package_asset(package_dir, &manifest.icon)?;
    let icon = manifest::icon_data_url(&manifest.icon, &icon_bytes)?;
    let InstalledMetadata {
        origin,
        unverified,
        bundled_update_version,
    } = install::inspect_installed(plugins_dir, state, &manifest);

    let mut readonly_paths: HashSet<String> = state
        .plugins
        .get(&manifest.id)
        .map(|record| record.package_files.iter().cloned().collect())
        .unwrap_or_default();
    if readonly_paths.is_empty()
        && let Ok(marker) = fs::read(package_dir.join(install::PACKAGE_FILES_MARKER))
        && let Ok(listed) = serde_json::from_slice::<Vec<String>>(&marker)
    {
        readonly_paths.extend(listed);
    }
    readonly_paths.insert("plugin.json".into());
    readonly_paths.insert(manifest.entry.clone());
    readonly_paths.insert(manifest.icon.clone());
    if let Some(ui_entry) = manifest.ui_entry() {
        readonly_paths.insert(ui_entry.to_owned());
    }
    let readonly_prefixes = manifest
        .ui_assets_dir()
        .map(|dir| format!("{dir}/"))
        .into_iter()
        .collect();

    Ok(LoadedManifest {
        manifest,
        package_dir: package_dir.to_path_buf(),
        package_files: readonly_paths.clone(),
        readonly_paths,
        readonly_prefixes,
        icon,
        origin,
        unverified,
        bundled_update_version,
    })
}

fn read_package_asset(package_dir: &Path, rel: &str) -> Result<Vec<u8>> {
    if !manifest::is_safe_relative_path(rel) {
        return Err(Error::Config(format!("invalid package path: {rel}")));
    }
    let mut cursor = package_dir.to_path_buf();
    for part in rel.split('/') {
        cursor.push(part);
        let meta = fs::symlink_metadata(&cursor)?;
        if meta.file_type().is_symlink() {
            return Err(Error::Config(format!(
                "symlink forbidden in package: {rel}"
            )));
        }
    }
    let meta = fs::symlink_metadata(&cursor)?;
    if !meta.file_type().is_file() {
        return Err(Error::Config(format!(
            "missing regular package file: {rel}"
        )));
    }
    Ok(fs::read(&cursor)?)
}

fn verify_package_dir(package_dir: &Path, rel: &str) -> Result<()> {
    if !manifest::is_safe_relative_path(rel) {
        return Err(Error::Config(format!("invalid package dir path: {rel}")));
    }
    let mut cursor = package_dir.to_path_buf();
    for part in rel.split('/') {
        cursor.push(part);
        let meta = fs::symlink_metadata(&cursor)?;
        if meta.file_type().is_symlink() || !meta.file_type().is_dir() {
            return Err(Error::Config(format!(
                "missing safe package directory: {rel}"
            )));
        }
    }
    Ok(())
}

fn require_app_version(manifest: &PluginManifest, app_version: &str) -> Result<()> {
    let Some(minimum) = &manifest.min_app_version else {
        return Ok(());
    };
    if manifest::version_at_least(app_version, minimum) {
        return Ok(());
    }
    Err(Error::Config(format!(
        "plugin '{}' requires app version {minimum} or newer (current {app_version})",
        manifest.id
    )))
}

/// Accepts a bare string or a locale map. `label` only runs on failure, so
/// the success path allocates nothing for diagnostics.
fn validate_localized_text(
    value: &serde_json::Value,
    label: impl FnOnce() -> String,
) -> Result<()> {
    match value {
        serde_json::Value::String(text) if !text.trim().is_empty() => Ok(()),
        serde_json::Value::Object(map)
            if !map.is_empty()
                && map
                    .values()
                    .all(|entry| entry.as_str().is_some_and(|text| !text.trim().is_empty())) =>
        {
            Ok(())
        }
        _ => Err(Error::Config(format!(
            "{} must be a non-empty string or a locale map of non-empty strings",
            label()
        ))),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ProviderRequirement {
    Required,
    Optional,
}

#[cfg(test)]
pub(super) fn validate_definition(
    plugin_id: &str,
    definition: &PluginModuleDefinition,
) -> Result<Vec<ValidatedProvider>> {
    validate_definition_with_policy(plugin_id, definition, ProviderRequirement::Required)
}

pub(super) fn validate_definition_with_policy(
    plugin_id: &str,
    definition: &PluginModuleDefinition,
    requirement: ProviderRequirement,
) -> Result<Vec<ValidatedProvider>> {
    if requirement == ProviderRequirement::Required && definition.providers.is_empty() {
        return Err(Error::Config(format!(
            "plugin '{plugin_id}' must define at least one provider"
        )));
    }
    let mut provider_ids = std::collections::HashSet::new();
    let mut validated = Vec::with_capacity(definition.providers.len());
    for provider in &definition.providers {
        validate_id(&provider.id, "plugin provider id")?;
        validate_localized_text(&provider.display_name, || {
            format!(
                "plugin '{plugin_id}' provider '{}' displayName",
                provider.id
            )
        })?;
        if provider.provider_type.trim().is_empty() {
            return Err(Error::Config(format!(
                "plugin '{plugin_id}' provider '{}' requires providerType",
                provider.id
            )));
        }
        if provider.catalog == CatalogMode::Live && !provider.has_models {
            return Err(Error::Config(format!(
                "plugin '{plugin_id}' provider '{}' live catalog requires models",
                provider.id
            )));
        }
        if provider.catalog == CatalogMode::Live && provider.resource_type.is_none() {
            return Err(Error::Config(format!(
                "plugin '{plugin_id}' provider '{}' live catalog requires a resource type",
                provider.id
            )));
        }
        if !provider_ids.insert(provider.id.clone()) {
            return Err(Error::Config(format!(
                "plugin '{plugin_id}' contains duplicate provider '{}'",
                provider.id
            )));
        }
        if let Some(resource_type) = &provider.resource_type
            && !definition
                .resources
                .iter()
                .any(|resource| &resource.resource_type == resource_type)
        {
            return Err(Error::Config(format!(
                "plugin '{plugin_id}' provider '{}' consumes undeclared resource '{resource_type}'",
                provider.id
            )));
        }
        // The checks above are the ones a user can act on; this one re-states
        // them as a type, so the host cannot construct an invalid provider.
        validated.push(
            provider
                .clone()
                .validated()
                .map_err(|error| Error::Config(format!("plugin '{plugin_id}' {error}")))?,
        );
    }
    let mut resource_types = std::collections::HashSet::new();
    for resource in &definition.resources {
        validate_id(&resource.resource_type, "plugin resource type")?;
        validate_localized_text(&resource.display_name, || {
            format!(
                "plugin '{plugin_id}' resource '{}' displayName",
                resource.resource_type
            )
        })?;
        if !resource_types.insert(resource.resource_type.clone()) {
            return Err(Error::Config(format!(
                "plugin '{plugin_id}' contains duplicate resource type '{}'",
                resource.resource_type
            )));
        }
        for method in &resource.add {
            validate_id(&method.id, "plugin add method id")?;
            validate_form_fields(plugin_id, &method.id, &method.fields)?;
        }
    }
    Ok(validated)
}

fn validate_form_fields(
    plugin_id: &str,
    method_id: &str,
    fields: &[crate::plugins::descriptor::FormFieldDefinition],
) -> Result<()> {
    if fields.is_empty() {
        return Err(Error::Config(format!(
            "plugin '{plugin_id}' form method '{method_id}' must declare at least one field"
        )));
    }
    let mut field_ids = std::collections::HashSet::new();
    for field in fields {
        validate_id(&field.id, "plugin form field id")?;
        if !field_ids.insert(field.id.clone()) {
            return Err(Error::Config(format!(
                "plugin '{plugin_id}' form method '{method_id}' contains duplicate field '{}'",
                field.id
            )));
        }
        validate_localized_text(&field.label, || {
            format!(
                "plugin '{plugin_id}' form method '{method_id}' field '{}' label",
                field.id
            )
        })?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plugins::descriptor::{
        AddMethodDefinition, FormFieldDefinition, ProviderDefinition, ResourceDefinition,
    };
    use crate::plugins::descriptor::{AddMethodKind, FormFieldKind};

    #[tokio::test]
    async fn bundled_magpie_seeds_once_and_loads_from_disk() {
        let root = tempfile::tempdir().unwrap();
        let catalog = PluginCatalog::for_test(root.path());
        let scan = catalog.scan().await.unwrap();
        assert!(scan.failed.is_empty());
        assert_eq!(scan.ready.len(), 1);
        let magpie = &scan.ready[0];
        assert_eq!(magpie.manifest.id, "dev.cursorbyoknext.plugins.magpie");
        assert_eq!(magpie.origin, PluginOrigin::Bundled);
        assert!(!magpie.unverified);
        assert!(magpie.bundled_update_version.is_none());
        assert_eq!(
            magpie.manifest.resource_origin_policy(),
            crate::plugins::manifest::ResourceOriginPolicy::Allowed
        );
        assert_eq!(magpie.manifest.network_hosts(), Vec::<String>::new());
        assert!(magpie.icon.starts_with("data:image/svg+xml;base64,"));
        assert_eq!(magpie.definition.providers[0].id, "magpie");
        assert_eq!(magpie.definition.resources[0].resource_type, "gateway");
        assert!(
            root.path()
                .join("plugins/dev.cursorbyoknext.plugins.magpie/plugin.json")
                .is_file()
        );
    }

    #[tokio::test]
    async fn scan_skips_the_host_data_directory() {
        let root = tempfile::tempdir().unwrap();
        let catalog = PluginCatalog::for_test(root.path());
        catalog.scan().await.unwrap();
        let data_dir = root.path().join("plugins").join(manifest::HOST_DATA_DIR);
        fs::create_dir_all(&data_dir).unwrap();
        fs::write(data_dir.join("plugin.json"), "{}").unwrap();

        let scan = catalog.scan().await.unwrap();
        assert!(scan.failed.is_empty());
        assert_eq!(scan.ready.len(), 1);
        assert_eq!(
            scan.ready[0].manifest.id,
            "dev.cursorbyoknext.plugins.magpie"
        );
    }

    #[test]
    fn accepts_form_add_methods_and_live_catalogs() {
        let definition = PluginModuleDefinition {
            providers: vec![ProviderDefinition {
                id: "gateway".into(),
                display_name: serde_json::json!("Gateway"),
                description: serde_json::Value::Null,
                provider_type: "openai".into(),
                resource_type: Some("gateway".into()),
                has_models: true,
                catalog: CatalogMode::Live,
            }],
            resources: vec![ResourceDefinition {
                resource_type: "gateway".into(),
                display_name: serde_json::json!("Gateways"),
                add: vec![AddMethodDefinition {
                    method_type: AddMethodKind::Form,
                    id: "connect".into(),
                    display_name: serde_json::json!("Connect"),
                    description: serde_json::Value::Null,
                    callback: None,
                    fields: vec![FormFieldDefinition {
                        id: "base-url".into(),
                        label: serde_json::json!("URL"),
                        field_type: FormFieldKind::Url,
                        required: true,
                        placeholder: serde_json::json!("http://127.0.0.1:3425"),
                    }],
                }],
                can_refresh: false,
                can_remove: false,
            }],
        };
        validate_definition("dev.example", &definition).unwrap();
    }
    #[test]
    fn collector_works_in_a_process_with_no_runtime_on_path_or_home() {
        let home = tempfile::tempdir().unwrap();
        for test in [
            "plugins::catalog::tests::bundled_magpie_seeds_once_and_loads_from_disk",
            "plugins::host::tests::magpie_catalog_through_quickjs",
        ] {
            let status = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", test])
                .env("PATH", "")
                .env("HOME", home.path())
                .status()
                .unwrap();
            assert!(status.success(), "no-runtime child failed: {test}");
        }
        assert!(!home.path().join(".bun").exists());
    }
}
