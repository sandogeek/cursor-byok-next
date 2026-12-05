//! Defines serializable plugin capability definitions and desktop descriptors.

use serde::{Deserialize, Serialize};

use super::{
    manifest::{
        ActionPlacement, ActionTarget, PluginManifest, PluginOrigin, WhenContext, eval_when_expr,
        eval_when_terms,
    },
    state::{ResourceRecord, ResourceState, StoredModel},
};

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PluginModuleDefinition {
    pub providers: Vec<ProviderDefinition>,
    #[serde(default)]
    pub resources: Vec<ResourceDefinition>,
}

pub type LocalizedText = serde_json::Value;

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProviderDefinition {
    pub id: String,
    pub display_name: LocalizedText,
    #[serde(default)]
    pub description: LocalizedText,
    pub provider_type: String,
    #[serde(default)]
    pub resource_type: Option<String>,
    pub has_models: bool,
    #[serde(default)]
    pub catalog: CatalogMode,
}

/// How a provider's model list is obtained.
#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CatalogMode {
    /// Ask the plugin for models the first time they are needed.
    Live,
    /// Only the models the plugin stored when a resource was added.
    #[default]
    Snapshot,
}

impl ProviderDefinition {
    /// The resource type a live catalog is read through, or `None` when this
    /// provider has no live catalog.
    #[must_use]
    pub fn live_resource_type(&self) -> Option<&str> {
        if !self.has_models || self.catalog != CatalogMode::Live {
            return None;
        }
        self.resource_type.as_deref()
    }

    /// The validated form of this declaration, or the reason it cannot be one.
    ///
    /// # Errors
    ///
    /// Fails when a live catalog has no models or names no resource type, or
    /// when a model list has no resource type to bind to.
    pub fn validated(self) -> Result<ValidatedProvider, ValidationError> {
        let models = match (self.has_models, self.catalog) {
            (false, _) => ModelSource::None,
            (true, CatalogMode::Live) => {
                let resource_type = self.resource_type.clone().ok_or_else(|| {
                    ValidationError::LiveCatalogWithoutResourceType(self.id.clone())
                })?;
                ModelSource::Live { resource_type }
            }
            (true, CatalogMode::Snapshot) => ModelSource::Snapshot {
                resource_type: self.resource_type.clone(),
            },
        };
        Ok(ValidatedProvider {
            definition: self,
            models,
        })
    }
}

/// A provider declaration that passed validation, with its model source
/// resolved.
///
/// The raw JSON shape keeps `hasModels`, `catalog` and `resourceType` as three
/// independent fields, which allows combinations that mean nothing. Once
/// validated, [`ModelSource`] states the one thing the rest of the app reads:
/// where the provider's models come from.
#[derive(Clone, Debug)]
pub struct ValidatedProvider {
    /// The declaration as the plugin wrote it, for the descriptor the UI reads.
    pub definition: ProviderDefinition,
    pub models: ModelSource,
}

impl ValidatedProvider {
    #[must_use]
    pub fn id(&self) -> &str {
        &self.definition.id
    }

    /// The resource type this provider's models or calls bind to, if any.
    #[must_use]
    pub fn bound_resource_type(&self) -> Option<&str> {
        match &self.models {
            ModelSource::None => self.definition.resource_type.as_deref(),
            ModelSource::Snapshot { resource_type } => resource_type.as_deref(),
            ModelSource::Live { resource_type } => Some(resource_type.as_str()),
        }
    }
}

/// Where a provider's models come from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ModelSource {
    /// The provider declares no models, so it never appears in the picker.
    None,
    /// Models the plugin listed when a resource was added. `resource_type` is
    /// `None` when the list does not bind to a stored resource.
    Snapshot { resource_type: Option<String> },
    /// Models listed live through stored resources of `resource_type`.
    Live { resource_type: String },
}

/// Why a provider declaration cannot become a [`ValidatedProvider`].
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ValidationError {
    #[error("provider '{0}' a live catalog requires a resource type")]
    LiveCatalogWithoutResourceType(String),
}

impl CatalogMode {
    /// The wire name Cursor and plugin manifests use.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Live => LIVE_CATALOG,
            Self::Snapshot => SNAPSHOT_CATALOG,
        }
    }
}

impl std::fmt::Display for CatalogMode {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.as_str())
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ResourceDefinition {
    #[serde(rename = "type")]
    pub resource_type: String,
    pub display_name: LocalizedText,
    #[serde(default)]
    pub add: Vec<AddMethodDefinition>,
    pub can_refresh: bool,
    pub can_remove: bool,
}

/// One "add a resource" flow. `fields` belongs to [`AddMethodKind::Form`] and
/// is empty for every other kind; `callback` is the OAuth redirect the host
/// listens on. The two extra kinds the SDK declares (`oauth2.0` and
/// `oauth2.authorization-code`) are rejected at load time, so only `form`
/// reaches this struct today.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AddMethodDefinition {
    #[serde(rename = "type")]
    pub method_type: AddMethodKind,
    pub id: String,
    pub display_name: LocalizedText,
    #[serde(default)]
    pub description: LocalizedText,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub callback: Option<OAuthCallbackDefinition>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fields: Vec<FormFieldDefinition>,
}

/// The kinds of "add a resource" flow a plugin can declare.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AddMethodKind {
    /// A form the host draws from [`FormFieldDefinition`]s.
    Form,
}

impl AddMethodKind {
    /// The wire name Cursor and plugin manifests use.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Form => FORM_ADD_METHOD,
        }
    }
}

/// The host-rendered input kinds a plugin form may ask for.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum FormFieldKind {
    /// A URL the host also registers as a network origin.
    Url,
    /// A value the host masks while typing.
    Secret,
    /// Free text.
    Text,
}

impl FormFieldKind {
    /// The wire name Cursor and plugin manifests use.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Url => FORM_FIELD_URL,
            Self::Secret => FORM_FIELD_SECRET,
            Self::Text => FORM_FIELD_TEXT,
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FormFieldDefinition {
    pub id: String,
    pub label: LocalizedText,
    #[serde(rename = "type")]
    pub field_type: FormFieldKind,
    #[serde(default)]
    pub required: bool,
    #[serde(default)]
    pub placeholder: LocalizedText,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OAuthCallbackDefinition {
    #[serde(default)]
    pub port: Option<u16>,
    #[serde(default)]
    pub path: Option<String>,
}

pub const FORM_ADD_METHOD: &str = "form";
pub const SNAPSHOT_CATALOG: &str = "snapshot";
pub const LIVE_CATALOG: &str = "live";
pub const FORM_FIELD_URL: &str = "url";
pub const FORM_FIELD_SECRET: &str = "secret";
pub const FORM_FIELD_TEXT: &str = "text";
pub use crate::model::{ADAPTER_ID_PREFIX, ModelId, model_id, parse_model_id};

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginDescriptor {
    pub id: String,
    pub name: String,
    pub version: String,
    pub author: Option<String>,
    pub icon: String,
    pub origin: PluginOrigin,
    pub unverified: bool,
    pub bundled_update_version: Option<String>,
    pub runtime_ready: bool,
    pub runtime_error: Option<String>,
    pub active_tasks: usize,
    pub providers: Vec<PluginProviderDescriptor>,
    pub resources: Vec<PluginResourceDescriptor>,
    pub views: Vec<PluginViewDescriptor>,
    pub actions: Vec<PluginActionDescriptor>,
}

/// What a plugin's own View may read about its business state.
///
/// It is derived from [`PluginDescriptor`] and therefore carries no saved
/// credentials: `privateData` only ever reaches the plugin worker.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginBusinessSnapshot {
    pub runtime_ready: bool,
    pub runtime_error: Option<String>,
    pub providers: Vec<PluginProviderDescriptor>,
    pub resources: Vec<PluginResourceDescriptor>,
}

impl PluginBusinessSnapshot {
    pub(crate) fn from_descriptor(descriptor: PluginDescriptor) -> Self {
        Self {
            runtime_ready: descriptor.runtime_ready,
            runtime_error: descriptor.runtime_error,
            providers: descriptor.providers,
            resources: descriptor.resources,
        }
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginViewDescriptor {
    pub id: String,
    pub display_name: LocalizedText,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginActionDescriptor {
    pub id: String,
    pub placement: ActionPlacement,
    pub display_name: LocalizedText,
    pub visible: bool,
    pub enabled: bool,
    pub target: ActionTarget,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum NoticeLevel {
    Info,
    Success,
    Warning,
    Error,
}

impl NoticeLevel {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Info => "info",
            Self::Success => "success",
            Self::Warning => "warning",
            Self::Error => "error",
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ActionNotice {
    pub level: NoticeLevel,
    pub message: LocalizedText,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CommandExecutionResult {
    pub notice: Option<ActionNotice>,
}

pub(super) fn describe_ui(
    manifest: &PluginManifest,
    context: WhenContext,
) -> (Vec<PluginViewDescriptor>, Vec<PluginActionDescriptor>) {
    let views = manifest
        .ui_views()
        .iter()
        .map(|view| PluginViewDescriptor {
            id: view.id.clone(),
            display_name: view.display_name.clone(),
        })
        .collect();
    let actions = manifest
        .ui_actions()
        .iter()
        .map(|action| {
            let matches = manifest.when_terms(&action.id).map_or_else(
                || eval_when_expr(action.when.as_deref(), context),
                |terms| eval_when_terms(terms, context),
            );
            let visible = match action.placement {
                ActionPlacement::Action => matches,
                ActionPlacement::Menu => true,
            };
            PluginActionDescriptor {
                id: action.id.clone(),
                placement: action.placement,
                display_name: action.display_name.clone(),
                visible,
                enabled: matches,
                target: action.target.clone(),
            }
        })
        .collect();
    (views, actions)
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginProviderDescriptor {
    pub id: String,
    pub plugin_id: String,
    pub display_name: LocalizedText,
    pub description: LocalizedText,
    pub provider_type: String,
    pub resource_type: Option<String>,
    pub has_models: bool,
    pub catalog: CatalogMode,
    pub configured: bool,
    pub models: Vec<PluginModelDescriptor>,
    pub catalog_error: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginModelDescriptor {
    pub id: String,
    pub plugin_id: String,
    /// Plugin display name. Not sent to Cursor, but kept so the descriptor
    /// still carries the whole source of a model.
    pub plugin_name: String,
    pub provider_id: String,
    pub model_id: String,
    pub display_name: String,
    pub description: Option<String>,
    pub provider_type: String,
    pub max_output_tokens: Option<u64>,
    pub images: bool,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginResourceDescriptor {
    #[serde(rename = "type")]
    pub resource_type: String,
    pub display_name: LocalizedText,
    pub add: Vec<AddMethodDefinition>,
    pub can_refresh: bool,
    pub can_remove: bool,
    pub storage_error: Option<String>,
    pub resources: Vec<PluginResourceView>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginResourceView {
    pub id: String,
    pub state: ResourceState,
    pub display_name: String,
    pub description: LocalizedText,
    pub created_at_ms: i64,
}

/// What a plugin's `resource.present` returns for one resource: the display
/// name, an optional localized description, and optional usage metrics.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ResourcePresentation {
    pub display_name: String,
    #[serde(default)]
    pub description: LocalizedText,
    #[serde(default)]
    pub metrics: Vec<serde_json::Value>,
}

impl PluginResourceView {
    /// Combines the stored record with the presentation the plugin returned.
    pub fn from_record(record: &ResourceRecord, presentation: ResourcePresentation) -> Self {
        Self {
            id: record.id.clone(),
            state: record.state.clone(),
            display_name: presentation.display_name,
            description: presentation.description,
            created_at_ms: record.created_at_ms,
        }
    }
}

impl PluginModelDescriptor {
    /// Projects one stored model into the flat shape the model picker reads.
    #[must_use]
    pub fn new(
        plugin_id: &str,
        plugin_name: &str,
        provider: &ValidatedProvider,
        model: &StoredModel,
    ) -> Self {
        let definition = &provider.definition;
        Self {
            id: model_id(plugin_id, &definition.id, model.id()),
            plugin_id: plugin_id.to_owned(),
            plugin_name: plugin_name.to_owned(),
            provider_id: definition.id.clone(),
            model_id: model.id().to_owned(),
            display_name: model.display_name.clone(),
            description: model.description.clone(),
            provider_type: definition.provider_type.clone(),
            max_output_tokens: model.max_output_tokens,
            images: model.images,
        }
    }
}

impl From<&PluginModelDescriptor> for crate::model::CatalogModel {
    fn from(model: &PluginModelDescriptor) -> Self {
        Self {
            id: model.id.clone(),
            model_id: model.model_id.clone(),
            display_name: model.display_name.clone(),
            description: model.description.clone(),
            provider_type: model.provider_type.clone(),
            max_output_tokens: model.max_output_tokens,
            images: model.images,
            context_window: None,
            efforts: None,
            fast: true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn provider(catalog: CatalogMode, resource_type: Option<&str>) -> ProviderDefinition {
        ProviderDefinition {
            id: "gateway".into(),
            display_name: serde_json::json!("Gateway"),
            description: serde_json::Value::Null,
            provider_type: "openai".into(),
            resource_type: resource_type.map(str::to_owned),
            has_models: true,
            catalog,
        }
    }

    #[test]
    fn a_provider_without_models_states_no_model_source() {
        let mut definition = provider(CatalogMode::Snapshot, Some("gateway"));
        definition.has_models = false;
        let validated = definition.validated().unwrap();

        assert_eq!(validated.models, ModelSource::None);
        assert_eq!(validated.bound_resource_type(), Some("gateway"));
    }

    #[test]
    fn a_snapshot_catalog_carries_its_optional_binding() {
        let validated = provider(CatalogMode::Snapshot, Some("gateway"))
            .validated()
            .unwrap();
        assert_eq!(
            validated.models,
            ModelSource::Snapshot {
                resource_type: Some("gateway".into())
            }
        );

        let unbound = provider(CatalogMode::Snapshot, None).validated().unwrap();
        assert_eq!(unbound.bound_resource_type(), None);
    }

    #[test]
    fn a_live_catalog_must_name_its_resource_type() {
        let validated = provider(CatalogMode::Live, Some("gateway"))
            .validated()
            .unwrap();
        assert_eq!(
            validated.models,
            ModelSource::Live {
                resource_type: "gateway".into()
            }
        );

        let error = provider(CatalogMode::Live, None).validated().unwrap_err();
        assert_eq!(
            error,
            ValidationError::LiveCatalogWithoutResourceType("gateway".into())
        );
    }
}
