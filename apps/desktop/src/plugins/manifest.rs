//! Defines and validates the static filesystem plugin manifest.

use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    path::Path,
};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

use unicode_normalization::UnicodeNormalization as _;

use super::{Error, Result};

pub const PLUGIN_API_VERSION: u32 = 1;
const MAX_CARD_ACTIONS: usize = 3;
const MAX_CARD_MENU_ITEMS: usize = 10;
pub(crate) const MAX_METHOD_TIMEOUT_MS: u64 = 30_000;
const MAX_METHOD_STRING_PARAM_CHARS: usize = 64 * 1024;

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PluginManifest {
    pub api_version: u32,
    pub id: String,
    pub name: String,
    pub version: String,
    #[serde(default)]
    pub author: Option<String>,
    #[serde(default)]
    pub min_app_version: Option<String>,
    pub icon: String,
    pub entry: String,
    #[serde(default)]
    permissions: PluginPermissions,
    #[serde(default)]
    ui: Option<PluginUiManifest>,
    #[serde(default)]
    methods: Vec<PluginMethodManifest>,
}

/// Whether a plugin may talk to the origin a user bound to a resource.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ResourceOriginPolicy {
    Allowed,
    Denied,
}

impl ResourceOriginPolicy {
    pub(super) fn is_allowed(self) -> bool {
        matches!(self, Self::Allowed)
    }
}

impl PluginManifest {
    pub(super) fn resource_origin_policy(&self) -> ResourceOriginPolicy {
        if self.permissions.resource_origin {
            ResourceOriginPolicy::Allowed
        } else {
            ResourceOriginPolicy::Denied
        }
    }

    pub(super) fn network_hosts(&self) -> Vec<String> {
        self.permissions.network.clone()
    }

    pub(crate) fn ui_entry(&self) -> Option<&str> {
        self.ui.as_ref().and_then(|ui| ui.entry.as_deref())
    }

    pub(crate) fn ui_assets_dir(&self) -> Option<&str> {
        self.ui.as_ref().and_then(|ui| ui.assets_dir.as_deref())
    }

    pub(crate) fn ui_views(&self) -> &[PluginViewManifest] {
        self.ui.as_ref().map_or(&[], |ui| ui.views.as_slice())
    }

    pub(crate) fn ui_actions(&self) -> &[PluginActionManifest] {
        self.ui.as_ref().map_or(&[], |ui| ui.actions.as_slice())
    }

    pub(crate) fn has_ui_or_methods(&self) -> bool {
        self.ui.is_some() || !self.methods.is_empty()
    }

    pub(crate) fn when_terms(&self, action_id: &str) -> Option<&[WhenTerm]> {
        self.ui.as_ref().and_then(|ui| {
            ui.actions
                .iter()
                .find(|action| action.id == action_id)
                .and_then(|action| action.when_terms.as_deref())
        })
    }

    pub(crate) fn validate_method_call(
        &self,
        method_id: &str,
        params: &serde_json::Value,
    ) -> Result<ValidatedMethodCall> {
        let Some(method) = self.methods.iter().find(|item| item.id == method_id) else {
            return Err(Error::NotFound(format!("unknown_method: {method_id}")));
        };

        let empty_map = serde_json::Map::new();
        let param_map = match params {
            serde_json::Value::Null => &empty_map,
            serde_json::Value::Object(map) => map,
            _ => {
                return Err(Error::Config(
                    "invalid_params: method params must be a JSON object".into(),
                ));
            }
        };

        for key in param_map.keys() {
            if !method.params.contains_key(key) {
                return Err(Error::Config(format!(
                    "invalid_params: unknown parameter '{key}'"
                )));
            }
        }
        for (name, schema) in &method.params {
            match param_map.get(name) {
                None | Some(serde_json::Value::Null) => {
                    if schema.is_required() {
                        return Err(Error::Config(format!(
                            "invalid_params: missing required parameter '{name}'"
                        )));
                    }
                }
                Some(value) if !matches_param_type(value, schema.kind()) => {
                    return Err(Error::Config(format!(
                        "invalid_params: parameter '{name}' has invalid type"
                    )));
                }
                Some(serde_json::Value::String(text))
                    if schema.kind() == MethodParamType::String
                        && text.chars().count() > MAX_METHOD_STRING_PARAM_CHARS =>
                {
                    return Err(Error::Config(format!(
                        "invalid_params: parameter '{name}' exceeds {MAX_METHOD_STRING_PARAM_CHARS} characters"
                    )));
                }
                Some(_) => {}
            }
        }

        let declared_hosts: HashSet<String> = self.permissions.network.iter().cloned().collect();
        let mut method_hosts = HashSet::new();
        for host in &method.network {
            if !declared_hosts.contains(host) {
                return Err(Error::Config(format!(
                    "denied: method '{method_id}' host '{host}' is outside permissions.network"
                )));
            }
            method_hosts.insert(host.clone());
        }

        let timeout_ms = method
            .timeout_ms
            .unwrap_or(MAX_METHOD_TIMEOUT_MS)
            .min(MAX_METHOD_TIMEOUT_MS);
        Ok(ValidatedMethodCall {
            network_hosts: method_hosts,
            timeout: std::time::Duration::from_millis(timeout_ms),
        })
    }
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PluginPermissions {
    #[serde(default)]
    pub network: Vec<String>,
    #[serde(default)]
    pub resource_origin: bool,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PluginUiManifest {
    #[serde(default)]
    pub entry: Option<String>,
    #[serde(default)]
    pub assets_dir: Option<String>,
    #[serde(default)]
    pub views: Vec<PluginViewManifest>,
    #[serde(default)]
    pub actions: Vec<PluginActionManifest>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PluginViewManifest {
    pub id: String,
    pub display_name: serde_json::Value,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ActionPlacement {
    Action,
    Menu,
}

impl ActionPlacement {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Action => "action",
            Self::Menu => "menu",
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum ActionTarget {
    View { view: String },
    Command { method: String },
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PluginActionManifest {
    pub id: String,
    pub placement: ActionPlacement,
    pub display_name: serde_json::Value,
    #[serde(default)]
    pub when: Option<String>,
    pub target: ActionTarget,
    #[serde(skip)]
    pub(crate) when_terms: Option<Vec<WhenTerm>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PluginOrigin {
    Bundled,
    UserInstalled,
}

impl PluginOrigin {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Bundled => "bundled",
            Self::UserInstalled => "user_installed",
        }
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PluginMethodManifest {
    pub id: String,
    #[serde(default)]
    pub params: BTreeMap<String, MethodParamSchema>,
    #[serde(default)]
    pub network: Vec<String>,
    #[serde(default)]
    pub timeout_ms: Option<u64>,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum MethodParamType {
    String,
    Number,
    Boolean,
}

fn default_required() -> bool {
    true
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(untagged)]
pub enum MethodParamSchema {
    Short(MethodParamType),
    Detailed {
        #[serde(rename = "type")]
        kind: MethodParamType,
        #[serde(default = "default_required")]
        required: bool,
    },
}

impl MethodParamSchema {
    fn kind(&self) -> MethodParamType {
        match self {
            Self::Short(kind) | Self::Detailed { kind, .. } => *kind,
        }
    }

    fn is_required(&self) -> bool {
        match self {
            Self::Short(_) => true,
            Self::Detailed { required, .. } => *required,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum WhenKey {
    Configured,
    HasError,
    RuntimeReady,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct WhenTerm {
    pub negated: bool,
    pub key: WhenKey,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct WhenContext {
    pub configured: bool,
    pub has_error: bool,
    pub runtime_ready: bool,
}

#[derive(Clone, Debug)]
pub(crate) struct ValidatedMethodCall {
    pub network_hosts: HashSet<String>,
    pub timeout: std::time::Duration,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PermissionFingerprint {
    pub network: BTreeSet<String>,
    pub methods: BTreeSet<String>,
    pub resource_origin: bool,
    pub digest: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PermissionChangeKind {
    Unchanged,
    Expanded,
    Narrowed,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PermissionDiff {
    pub kind: PermissionChangeKind,
    pub added_network: Vec<String>,
    pub removed_network: Vec<String>,
    pub added_methods: Vec<String>,
    pub removed_methods: Vec<String>,
    pub resource_origin_changed: Option<bool>,
}

impl PluginManifest {
    /// Checks every field the loader relies on before a plugin runs: API version,
    /// ids, entry and icon paths, and the network allowlist.
    ///
    /// # Errors
    ///
    /// Fails on any of the above, including a path that escapes `directory`.
    pub fn validate(&mut self) -> Result<()> {
        if self.api_version != PLUGIN_API_VERSION {
            return Err(Error::Config(format!(
                "plugin '{}' uses unsupported API version {}",
                self.id, self.api_version
            )));
        }
        validate_plugin_id(&self.id)?;
        require_non_empty(&self.name, "plugin name")?;
        Version::parse(&self.version)
            .ok_or_else(|| Error::Config(format!("invalid plugin version: {}", self.version)))?;
        if let Some(minimum) = &self.min_app_version {
            if Version::parse(minimum).is_none() {
                return Err(Error::Config(format!(
                    "invalid plugin minAppVersion: {minimum}"
                )));
            }
            if !version_at_least(env!("CARGO_PKG_VERSION"), minimum) {
                return Err(Error::Config(format!(
                    "plugin '{}' requires app version {minimum} or newer",
                    self.id
                )));
            }
        }
        if !is_safe_relative_path(&self.entry)
            || std::path::Path::new(&self.entry)
                .extension()
                .is_none_or(|ext| ext != "js")
        {
            return Err(Error::Config("invalid plugin entry module path".into()));
        }
        if !is_safe_relative_path(&self.icon)
            || std::path::Path::new(&self.icon)
                .extension()
                .is_none_or(|ext| ext != "svg" && ext != "png")
        {
            return Err(Error::Config("invalid plugin icon path".into()));
        }
        let mut hosts = HashSet::new();
        for host in &mut self.permissions.network {
            validate_network_host(host)?;
            *host = host.to_ascii_lowercase();
            if !hosts.insert(host.clone()) {
                return Err(Error::Config(format!(
                    "plugin '{}' contains duplicate network host '{host}'",
                    self.id
                )));
            }
        }
        let method_ids = validate_methods(&self.id, &mut self.methods, &hosts)?;
        if let Some(ui) = &mut self.ui {
            validate_ui(&self.id, ui, &method_ids)?;
        }
        Ok(())
    }

    #[must_use]
    pub fn permission_fingerprint(&self) -> PermissionFingerprint {
        let network: BTreeSet<String> = self.permissions.network.iter().cloned().collect();
        let methods: BTreeSet<String> = self
            .methods
            .iter()
            .map(|method| method.id.clone())
            .collect();
        let canonical = serde_json::json!({
            "network": &network,
            "methods": &methods,
            "resourceOrigin": self.permissions.resource_origin,
        });
        let digest = hex::encode(Sha256::digest(canonical.to_string().as_bytes()));
        PermissionFingerprint {
            network,
            methods,
            resource_origin: self.permissions.resource_origin,
            digest,
        }
    }

    #[must_use]
    pub fn permission_diff(&self, next: &Self) -> PermissionDiff {
        diff_permissions(
            &self.permission_fingerprint(),
            &next.permission_fingerprint(),
        )
    }
}

pub(crate) fn diff_permissions(
    previous: &PermissionFingerprint,
    next: &PermissionFingerprint,
) -> PermissionDiff {
    let added_network: Vec<String> = next
        .network
        .difference(&previous.network)
        .cloned()
        .collect();
    let removed_network: Vec<String> = previous
        .network
        .difference(&next.network)
        .cloned()
        .collect();
    let added_methods: Vec<String> = next
        .methods
        .difference(&previous.methods)
        .cloned()
        .collect();
    let removed_methods: Vec<String> = previous
        .methods
        .difference(&next.methods)
        .cloned()
        .collect();
    let resource_origin_changed =
        (previous.resource_origin != next.resource_origin).then_some(next.resource_origin);

    let expanded = !added_network.is_empty()
        || !added_methods.is_empty()
        || resource_origin_changed == Some(true);
    let narrowed = !removed_network.is_empty()
        || !removed_methods.is_empty()
        || resource_origin_changed == Some(false);

    let kind = if expanded {
        PermissionChangeKind::Expanded
    } else if narrowed {
        PermissionChangeKind::Narrowed
    } else {
        PermissionChangeKind::Unchanged
    };

    PermissionDiff {
        kind,
        added_network,
        removed_network,
        added_methods,
        removed_methods,
        resource_origin_changed,
    }
}

pub(crate) fn parse_when_expr(expr: &str) -> Result<Vec<WhenTerm>> {
    if expr.trim().is_empty() {
        return Err(Error::Config(
            "plugin action 'when' must not be empty".into(),
        ));
    }
    let mut terms = Vec::new();
    for raw_term in expr.split("&&") {
        let token = raw_term.trim();
        if token.is_empty() {
            return Err(Error::Config(format!(
                "invalid plugin 'when' expression: {expr}"
            )));
        }
        let (negated, key_str) = match token.strip_prefix('!') {
            Some(rest) => (true, rest),
            None => (false, token),
        };
        let key = match key_str {
            "configured" => WhenKey::Configured,
            "hasError" => WhenKey::HasError,
            "runtimeReady" => WhenKey::RuntimeReady,
            _ => {
                return Err(Error::Config(format!(
                    "unsupported key in plugin 'when' expression: {key_str}"
                )));
            }
        };
        terms.push(WhenTerm { negated, key });
    }
    Ok(terms)
}

pub(crate) fn eval_when_expr(expr: Option<&str>, context: WhenContext) -> bool {
    let Some(expr) = expr else {
        return true;
    };
    let Ok(terms) = parse_when_expr(expr) else {
        return false;
    };
    eval_when_terms(&terms, context)
}

pub(crate) fn eval_when_terms(terms: &[WhenTerm], context: WhenContext) -> bool {
    terms.iter().all(|term| {
        let value = match term.key {
            WhenKey::Configured => context.configured,
            WhenKey::HasError => context.has_error,
            WhenKey::RuntimeReady => context.runtime_ready,
        };
        if term.negated { !value } else { value }
    })
}

fn matches_param_type(value: &serde_json::Value, kind: MethodParamType) -> bool {
    match kind {
        MethodParamType::String => value.is_string(),
        MethodParamType::Number => value.is_number(),
        MethodParamType::Boolean => value.is_boolean(),
    }
}

fn validate_methods(
    plugin_id: &str,
    methods: &mut [PluginMethodManifest],
    allowed_network: &HashSet<String>,
) -> Result<HashSet<String>> {
    let mut seen_methods = HashSet::new();
    for method in methods {
        validate_id(&method.id, "plugin method id")?;
        if !seen_methods.insert(method.id.clone()) {
            return Err(Error::Config(format!(
                "plugin '{plugin_id}' contains duplicate method '{}'",
                method.id
            )));
        }
        if method
            .timeout_ms
            .is_some_and(|ms| ms == 0 || ms > MAX_METHOD_TIMEOUT_MS)
        {
            return Err(Error::Config(format!(
                "plugin '{plugin_id}' method '{}' timeoutMs must be within 1..={MAX_METHOD_TIMEOUT_MS}",
                method.id
            )));
        }
        let mut method_hosts = HashSet::new();
        for host in &mut method.network {
            validate_network_host(host)?;
            *host = host.to_ascii_lowercase();
            if !method_hosts.insert(host.clone()) {
                return Err(Error::Config(format!(
                    "plugin '{plugin_id}' method '{}' contains duplicate host '{host}'",
                    method.id
                )));
            }
            if !allowed_network.contains(host) {
                return Err(Error::Config(format!(
                    "plugin '{plugin_id}' method '{}' host '{host}' must be a subset of permissions.network",
                    method.id
                )));
            }
        }
    }
    Ok(seen_methods)
}

fn validate_ui(
    plugin_id: &str,
    ui: &mut PluginUiManifest,
    method_ids: &HashSet<String>,
) -> Result<()> {
    if let Some(entry) = &ui.entry {
        if !is_safe_relative_path(entry)
            || Path::new(entry).extension().is_none_or(|ext| ext != "js")
        {
            return Err(Error::Config("invalid plugin ui.entry path".into()));
        }
    } else if !ui.views.is_empty() {
        return Err(Error::Config(
            "plugin ui.entry is required when ui.views are declared".into(),
        ));
    }
    if let Some(assets_dir) = &ui.assets_dir
        && !is_safe_relative_path(assets_dir)
    {
        return Err(Error::Config("invalid plugin ui.assetsDir path".into()));
    }

    let mut view_ids = HashSet::new();
    for view in &ui.views {
        validate_id(&view.id, "plugin view id")?;
        if view.id == "prototype" {
            return Err(Error::Config(format!(
                "plugin '{plugin_id}' must not use reserved view id 'prototype'"
            )));
        }
        validate_localized_text(&view.display_name, "plugin view displayName")?;
        if !view_ids.insert(view.id.clone()) {
            return Err(Error::Config(format!(
                "plugin '{plugin_id}' contains duplicate view '{}'",
                view.id
            )));
        }
    }

    let mut action_ids = HashSet::new();
    let mut action_count = 0usize;
    let mut menu_count = 0usize;
    for action in &mut ui.actions {
        validate_id(&action.id, "plugin action id")?;
        validate_localized_text(&action.display_name, "plugin action displayName")?;
        if !action_ids.insert(action.id.clone()) {
            return Err(Error::Config(format!(
                "plugin '{plugin_id}' contains duplicate action '{}'",
                action.id
            )));
        }
        match action.placement {
            ActionPlacement::Action => {
                action_count += 1;
                if action_count > MAX_CARD_ACTIONS {
                    return Err(Error::Config(format!(
                        "plugin '{plugin_id}' exceeds max {MAX_CARD_ACTIONS} card actions"
                    )));
                }
            }
            ActionPlacement::Menu => {
                menu_count += 1;
                if menu_count > MAX_CARD_MENU_ITEMS {
                    return Err(Error::Config(format!(
                        "plugin '{plugin_id}' exceeds max {MAX_CARD_MENU_ITEMS} card menu items"
                    )));
                }
            }
        }
        action.when_terms = match &action.when {
            Some(when) => Some(parse_when_expr(when)?),
            None => None,
        };
        match &action.target {
            ActionTarget::View { view } => {
                if !view_ids.contains(view) {
                    return Err(Error::Config(format!(
                        "plugin '{plugin_id}' action '{}' references unknown view '{view}'",
                        action.id
                    )));
                }
            }
            ActionTarget::Command { method } => {
                if !method_ids.contains(method) {
                    return Err(Error::Config(format!(
                        "plugin '{plugin_id}' action '{}' references unknown method '{method}'",
                        action.id
                    )));
                }
            }
        }
    }
    Ok(())
}

fn validate_localized_text(value: &serde_json::Value, label: &str) -> Result<()> {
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
        _ => Err(Error::Config(format!("{label} must be non-empty text"))),
    }
}

/// A `major.minor.patch` plugin version, ignoring pre-release and build tags.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Version {
    major: u64,
    minor: u64,
    patch: u64,
}

impl Version {
    /// Parses `major.minor.patch`, ignoring anything after `-` or `+`.
    pub(super) fn parse(value: &str) -> Option<Self> {
        let core = value.split(['-', '+']).next()?;
        let mut parts = core.split('.');
        let version = Self {
            major: parts.next()?.parse().ok()?,
            minor: parts.next()?.parse().ok()?,
            patch: parts.next()?.parse().ok()?,
        };
        parts.next().is_none().then_some(version)
    }
}

pub(super) fn version_at_least(actual: &str, minimum: &str) -> bool {
    match (Version::parse(actual), Version::parse(minimum)) {
        (Some(actual), Some(minimum)) => actual >= minimum,
        _ => false,
    }
}

pub(super) fn version_gt(candidate: &str, current: &str) -> bool {
    match (Version::parse(candidate), Version::parse(current)) {
        (Some(candidate), Some(current)) => candidate > current,
        _ => false,
    }
}

pub(super) fn is_safe_relative_path(path: &str) -> bool {
    let folded: String = path.nfc().collect();
    if folded.is_empty()
        || folded.starts_with('/')
        || folded.ends_with('/')
        || folded.contains('\\')
        || folded.contains('\0')
    {
        return false;
    }
    if folded
        .split('/')
        .next()
        .is_some_and(|head| head.contains(':'))
    {
        return false;
    }
    folded
        .split('/')
        .all(|part| !part.is_empty() && part != "." && part != "..")
}

pub(crate) fn fold_path_key(rel: &str) -> String {
    rel.nfc().collect::<String>().to_ascii_lowercase()
}

/// Validates icon bytes against the declared extension (`.svg` or `.png`) and
/// encodes them as a data URL for desktop rendering.
pub(super) fn icon_data_url(relative_path: &str, bytes: &[u8]) -> Result<String> {
    const MAX_ICON_BYTES: usize = 512 * 1024;
    if bytes.len() > MAX_ICON_BYTES {
        return Err(Error::Config("plugin icon exceeds 512 KiB".into()));
    }
    match Path::new(relative_path)
        .extension()
        .and_then(|ext| ext.to_str())
    {
        Some("svg") => {
            let svg = std::str::from_utf8(bytes)
                .map_err(|_| Error::Config("plugin SVG icon is not UTF-8".into()))?;
            if !svg.contains("<svg") {
                return Err(Error::Config("plugin SVG icon lacks <svg root".into()));
            }
            Ok(format!(
                "data:image/svg+xml;base64,{}",
                STANDARD.encode(bytes)
            ))
        }
        Some("png") => {
            const PNG_MAGIC: &[u8; 8] = b"\x89PNG\r\n\x1a\n";
            if !bytes.starts_with(PNG_MAGIC) {
                return Err(Error::Config("plugin PNG icon has invalid header".into()));
            }
            Ok(format!("data:image/png;base64,{}", STANDARD.encode(bytes)))
        }
        _ => Err(Error::Config("invalid plugin icon path".into())),
    }
}

/// Host-owned sibling of installed packages under `plugins/`. A plugin whose
/// id is this name would collide with [`crate::plugins::state::data::PluginDataStore`].
pub(crate) const HOST_DATA_DIR: &str = "data";

/// Ids are `[a-z0-9]+` runs joined by `.`, `_` or `-`, e.g. `dev.example.app`.
pub(crate) fn validate_id(value: &str, label: &str) -> Result<()> {
    if is_dotted_id(value) {
        Ok(())
    } else {
        Err(Error::Config(format!("invalid {label}: {value}")))
    }
}

pub(crate) fn validate_plugin_id(value: &str) -> Result<()> {
    validate_id(value, "plugin id")?;
    if value == HOST_DATA_DIR {
        return Err(Error::Config(format!("plugin id '{value}' is reserved")));
    }
    Ok(())
}

fn is_dotted_id(value: &str) -> bool {
    !value.is_empty()
        && value.split(['.', '_', '-']).all(|segment| {
            !segment.is_empty()
                && segment
                    .bytes()
                    .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit())
        })
}

fn validate_network_host(value: &str) -> Result<()> {
    if value.is_empty()
        || value.contains('/')
        || value.contains(':')
        || value.starts_with('.')
        || value.ends_with('.')
    {
        return Err(Error::Config(format!(
            "invalid plugin network host: {value}"
        )));
    }
    let parsed = url::Url::parse(&format!("https://{value}")).map_err(|error| {
        Error::Config(format!("invalid plugin network host '{value}': {error}"))
    })?;
    if parsed.host_str() != Some(value) {
        return Err(Error::Config(format!(
            "invalid plugin network host: {value}"
        )));
    }
    Ok(())
}

fn require_non_empty(value: &str, label: &str) -> Result<()> {
    if value.trim().is_empty() {
        return Err(Error::Config(format!("{label} is required")));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plugin_id_data_is_reserved_for_the_host_store() {
        assert!(validate_plugin_id("data").is_err());
        assert!(validate_plugin_id("dev.example.plugin").is_ok());
        assert!(validate_id("data", "plugin method id").is_ok());
    }

    #[test]
    fn rejects_urls_in_network_host_allowlist() {
        assert!(validate_network_host("https://example.com").is_err());
        assert!(validate_network_host("example.com:443").is_err());
        assert!(validate_network_host("example.com").is_ok());
    }

    #[test]
    fn resource_origin_defaults_to_false() {
        let permissions: PluginPermissions = serde_json::from_value(serde_json::json!({
            "network": ["example.com"]
        }))
        .unwrap();
        assert!(!permissions.resource_origin);
    }

    #[test]
    fn ui_actions_methods_and_when_validate() {
        let mut manifest: PluginManifest = serde_json::from_value(serde_json::json!({
            "apiVersion": 1,
            "id": "dev.example.plugin",
            "name": "Example",
            "version": "1.0.0",
            "icon": "assets/icon.svg",
            "entry": "main.js",
            "permissions": { "network": ["api.example.com"], "resourceOrigin": false },
            "ui": {
                "entry": "ui/bundle.js",
                "assetsDir": "ui/assets",
                "views": [{ "id": "accounts", "displayName": { "en-US": "Accounts" } }],
                "actions": [
                    {
                        "id": "open-accounts",
                        "placement": "action",
                        "displayName": "Accounts",
                        "target": { "type": "view", "view": "accounts" }
                    },
                    {
                        "id": "refresh",
                        "placement": "menu",
                        "displayName": { "en-US": "Refresh" },
                        "when": "configured && !hasError && runtimeReady",
                        "target": { "type": "command", "method": "usage.query" }
                    }
                ]
            },
            "methods": [
                {
                    "id": "usage.query",
                    "params": {
                        "accountId": "string",
                        "limit": { "type": "number", "required": false }
                    },
                    "network": ["api.example.com"],
                    "timeoutMs": 15_000
                }
            ]
        }))
        .unwrap();
        manifest.validate().unwrap();

        assert!(eval_when_expr(
            Some("configured && !hasError && runtimeReady"),
            WhenContext {
                configured: true,
                has_error: false,
                runtime_ready: true,
            }
        ));
        assert!(!eval_when_expr(
            Some("configured && !hasError"),
            WhenContext {
                configured: true,
                has_error: true,
                runtime_ready: true,
            }
        ));

        let call = manifest
            .validate_method_call("usage.query", &serde_json::json!({ "accountId": "a1" }))
            .unwrap();
        assert!(call.network_hosts.contains("api.example.com"));
        assert!(
            manifest
                .validate_method_call("missing", &serde_json::json!({}))
                .is_err()
        );
        assert!(
            manifest
                .validate_method_call("usage.query", &serde_json::json!({}))
                .is_err()
        );
        assert!(
            manifest
                .validate_method_call(
                    "usage.query",
                    &serde_json::json!({ "accountId": "a1", "extra": 1 })
                )
                .is_err()
        );
    }

    #[test]
    fn permission_fingerprint_and_diff_ignore_ui_and_detect_expansion() {
        let base: PluginManifest = serde_json::from_value(serde_json::json!({
            "apiVersion": 1, "id": "dev.example.plugin", "name": "Example", "version": "1.0.0",
            "icon": "assets/icon.svg", "entry": "main.js",
            "permissions": { "network": ["api.example.com"], "resourceOrigin": false },
            "methods": [{ "id": "usage.query" }]
        }))
        .unwrap();
        let same_ui_changed: PluginManifest = serde_json::from_value(serde_json::json!({
            "apiVersion": 1, "id": "dev.example.plugin", "name": "Example", "version": "1.0.1",
            "icon": "assets/icon.svg", "entry": "main.js",
            "permissions": { "network": ["api.example.com"], "resourceOrigin": false },
            "ui": { "entry": "ui/v2.js", "views": [], "actions": [] },
            "methods": [{ "id": "usage.query" }]
        }))
        .unwrap();
        assert_eq!(
            base.permission_fingerprint(),
            same_ui_changed.permission_fingerprint()
        );
        assert_eq!(
            base.permission_diff(&same_ui_changed).kind,
            PermissionChangeKind::Unchanged
        );

        let expanded: PluginManifest = serde_json::from_value(serde_json::json!({
            "apiVersion": 1, "id": "dev.example.plugin", "name": "Example", "version": "1.1.0",
            "icon": "assets/icon.svg", "entry": "main.js",
            "permissions": { "network": ["api.example.com", "cdn.example.com"], "resourceOrigin": true },
            "methods": [{ "id": "usage.query" }, { "id": "accounts.add" }]
        }))
        .unwrap();
        let diff = base.permission_diff(&expanded);
        assert_eq!(diff.kind, PermissionChangeKind::Expanded);
        assert_eq!(diff.added_network, vec!["cdn.example.com"]);
        assert_eq!(diff.added_methods, vec!["accounts.add"]);
        assert_eq!(diff.resource_origin_changed, Some(true));
    }

    #[test]
    fn rejects_invalid_ui_limits_methods_network_subset_and_when() {
        for bad in [
            serde_json::json!({
                "apiVersion": 1, "id": "dev.example.bad", "name": "Bad", "version": "1.0.0",
                "icon": "assets/icon.svg", "entry": "main.js",
                "ui": { "views": [{ "id": "v1", "displayName": "V1" }] }
            }),
            serde_json::json!({
                "apiVersion": 1, "id": "dev.example.bad", "name": "Bad", "version": "1.0.0",
                "icon": "assets/icon.svg", "entry": "main.js",
                "methods": [{ "id": "m1", "network": ["not-declared.example.com"] }]
            }),
            serde_json::json!({
                "apiVersion": 1, "id": "dev.example.bad", "name": "Bad", "version": "1.0.0",
                "icon": "assets/icon.svg", "entry": "main.js",
                "methods": [{ "id": "m1" }],
                "ui": { "actions": [{ "id": "a1", "placement": "action", "displayName": "A", "when": "configured || hasError", "target": { "type": "command", "method": "m1" } }] }
            }),
            serde_json::json!({
                "apiVersion": 1, "id": "dev.example.bad", "name": "Bad", "version": "1.0.0",
                "icon": "assets/icon.svg", "entry": "main.js",
                "methods": [{ "id": "m1" }],
                "ui": { "actions": [
                    { "id": "a1", "placement": "action", "displayName": "1", "target": { "type": "command", "method": "m1" } },
                    { "id": "a2", "placement": "action", "displayName": "2", "target": { "type": "command", "method": "m1" } },
                    { "id": "a3", "placement": "action", "displayName": "3", "target": { "type": "command", "method": "m1" } },
                    { "id": "a4", "placement": "action", "displayName": "4", "target": { "type": "command", "method": "m1" } }
                ] }
            }),
        ] {
            let mut parsed: PluginManifest = serde_json::from_value(bad).unwrap();
            assert!(parsed.validate().is_err());
        }
    }
}
