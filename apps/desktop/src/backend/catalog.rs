//! Publishes configured Magpie models into Cursor's picker.

use std::{fs, path::PathBuf, sync::Arc};

use axum::{
    body::Body,
    extract::Extension,
    http::{Request, Response},
};
use parking_lot::RwLock;
use prost::Message;
use serde::{Deserialize, Serialize};
use tokio::sync::watch;

use crate::{
    Result,
    backend::proxy::{self, CursorProxy},
    backend::{ContextChoice, ContextPreset},
    loop_service::{AskQuestionSettings, SubagentMode},
    model::CatalogModel,
    protocol::{self, proto::agent::v1 as agent},
    providers::ProviderStore,
};

const CLI_LOCAL_MODEL_API_KEY: &str = "cursor-byok-next-local";

const EFFORTS: [(&str, &str); 5] = [
    ("low", "Low"),
    ("medium", "Medium"),
    ("high", "High"),
    ("xhigh", "Extra High"),
    ("max", "Max"),
];
/// Cursor shows no degradation warning for `0`.
const DEGRADATION_NONE: i32 = 0;
/// Section index of the plugin group in the model picker.
const NAMED_MODEL_SECTION: i32 = 1;
/// Vendor id Cursor reserves for user-provided models.
const VENDOR_ID_BYOK: i32 = 6;

#[derive(Clone, PartialEq, Message, Serialize)]
#[serde(rename_all = "camelCase")]
struct AvailableModelsAddition {
    #[prost(string, repeated, tag = "1")]
    #[serde(skip_serializing_if = "Vec::is_empty")]
    model_names: Vec<String>,
    #[prost(message, repeated, tag = "2")]
    #[serde(skip_serializing_if = "Vec::is_empty")]
    models: Vec<AvailableModel>,
    /// Cursor keeps Auto (the routed-model view) unless this is true. Only set
    /// when the picker is local-only; merging it into an official reply would
    /// hide Auto even while official models are still listed.
    #[prost(bool, tag = "11")]
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    use_model_parameters: bool,
    #[prost(message, optional, tag = "15")]
    #[serde(skip_serializing_if = "Option::is_none")]
    display_configuration: Option<ModelPickerDisplayConfiguration>,
}

#[derive(Clone, PartialEq, Message, Serialize)]
#[serde(rename_all = "camelCase")]
struct ModelPickerDisplayConfiguration {
    #[prost(message, optional, tag = "1")]
    #[serde(skip_serializing_if = "Option::is_none")]
    routed_model_view_config: Option<RoutedModelViewConfig>,
}

#[derive(Clone, PartialEq, Message, Serialize)]
#[serde(rename_all = "camelCase")]
struct RoutedModelViewConfig {
    #[prost(bool, optional, tag = "5")]
    #[serde(skip_serializing_if = "Option::is_none")]
    hide_routed_model_view: Option<bool>,
}

#[derive(Clone, PartialEq, Message, Serialize)]
#[serde(rename_all = "camelCase")]
struct AvailableModel {
    #[prost(string, tag = "1")]
    name: String,
    #[prost(bool, tag = "2")]
    default_on: bool,
    #[prost(bool, optional, tag = "5")]
    #[serde(skip_serializing_if = "Option::is_none")]
    supports_agent: Option<bool>,
    #[prost(int32, optional, tag = "6")]
    #[serde(skip_serializing_if = "Option::is_none")]
    degradation_status: Option<i32>,
    #[prost(message, optional, tag = "8")]
    #[serde(skip_serializing_if = "Option::is_none")]
    tooltip_data: Option<TooltipData>,
    #[prost(bool, optional, tag = "9")]
    #[serde(skip_serializing_if = "Option::is_none")]
    supports_thinking: Option<bool>,
    #[prost(bool, optional, tag = "10")]
    #[serde(skip_serializing_if = "Option::is_none")]
    supports_images: Option<bool>,
    #[prost(bool, optional, tag = "14")]
    #[serde(skip_serializing_if = "Option::is_none")]
    supports_max_mode: Option<bool>,
    #[prost(string, optional, tag = "17")]
    #[serde(skip_serializing_if = "Option::is_none")]
    client_display_name: Option<String>,
    #[prost(string, optional, tag = "18")]
    #[serde(skip_serializing_if = "Option::is_none")]
    server_model_name: Option<String>,
    #[prost(bool, optional, tag = "19")]
    #[serde(skip_serializing_if = "Option::is_none")]
    supports_non_max_mode: Option<bool>,
    #[prost(message, optional, tag = "20")]
    #[serde(skip_serializing_if = "Option::is_none")]
    tooltip_data_for_max_mode: Option<TooltipData>,
    #[prost(bool, optional, tag = "21")]
    #[serde(skip_serializing_if = "Option::is_none")]
    is_recommended_for_background_composer: Option<bool>,
    #[prost(bool, optional, tag = "22")]
    #[serde(skip_serializing_if = "Option::is_none")]
    supports_plan_mode: Option<bool>,
    #[prost(string, optional, tag = "24")]
    #[serde(skip_serializing_if = "Option::is_none")]
    inputbox_short_model_name: Option<String>,
    #[prost(bool, optional, tag = "25")]
    #[serde(skip_serializing_if = "Option::is_none")]
    supports_sandboxing: Option<bool>,
    #[prost(bool, optional, tag = "26")]
    #[serde(skip_serializing_if = "Option::is_none")]
    supports_cmd_k: Option<bool>,
    #[prost(message, repeated, tag = "29")]
    #[serde(skip_serializing_if = "Vec::is_empty")]
    parameter_definitions: Vec<ModelParameterDefinition>,
    #[prost(message, repeated, tag = "30")]
    #[serde(skip_serializing_if = "Vec::is_empty")]
    variants: Vec<ModelVariant>,
    #[prost(string, repeated, tag = "36")]
    #[serde(skip_serializing_if = "Vec::is_empty")]
    legacy_slugs: Vec<String>,
    #[prost(int32, optional, tag = "38")]
    #[serde(skip_serializing_if = "Option::is_none")]
    named_model_section_index: Option<i32>,
    #[prost(string, optional, tag = "41")]
    #[serde(skip_serializing_if = "Option::is_none")]
    vendor_name: Option<String>,
    #[prost(message, optional, tag = "42")]
    #[serde(skip_serializing_if = "Option::is_none")]
    vendor: Option<AvailableModelVendor>,
    /// Whether Cursor may show Auto-Review (Smart Auto) for this model.
    #[prost(bool, optional, tag = "45")]
    #[serde(skip_serializing_if = "Option::is_none")]
    supports_smart_mode_classifier: Option<bool>,
    /// Declared so the wire schema matches upstream, but never populated:
    /// a per-row accent badge on every plugin model is noise, not a status.
    #[prost(message, repeated, tag = "48")]
    #[serde(skip_serializing_if = "Vec::is_empty")]
    model_picker_badges: Vec<ModelPickerBadge>,
}

#[derive(Clone, PartialEq, Message, Serialize)]
#[serde(rename_all = "camelCase")]
struct TooltipData {
    #[prost(string, optional, tag = "7")]
    #[serde(skip_serializing_if = "Option::is_none")]
    markdown_content: Option<String>,
}

#[derive(Clone, PartialEq, Message, Serialize)]
#[serde(rename_all = "camelCase")]
struct ModelParameterDefinition {
    #[prost(string, tag = "1")]
    id: String,
    #[prost(string, tag = "2")]
    name: String,
    #[prost(string, optional, tag = "3")]
    #[serde(skip_serializing_if = "Option::is_none")]
    markdown_tooltip: Option<String>,
    #[prost(message, optional, tag = "4")]
    #[serde(skip_serializing_if = "Option::is_none")]
    parameter_type: Option<ModelParameterType>,
    #[prost(bool, optional, tag = "5")]
    #[serde(skip_serializing_if = "Option::is_none")]
    is_cycleable_by_hotkey: Option<bool>,
}

#[derive(Clone, PartialEq, Message, Serialize)]
#[serde(rename_all = "camelCase")]
struct ModelParameterType {
    #[prost(message, optional, tag = "1")]
    #[serde(skip_serializing_if = "Option::is_none")]
    boolean_parameter: Option<BooleanParameter>,
    #[prost(message, optional, tag = "2")]
    #[serde(skip_serializing_if = "Option::is_none")]
    enum_parameter: Option<EnumParameter>,
}

#[derive(Clone, PartialEq, Message, Serialize)]
#[serde(rename_all = "camelCase")]
struct BooleanParameter {
    #[prost(message, repeated, tag = "1")]
    #[serde(skip_serializing_if = "Vec::is_empty")]
    values: Vec<BooleanParameterValue>,
}

#[derive(Clone, PartialEq, Message, Serialize)]
#[serde(rename_all = "camelCase")]
struct BooleanParameterValue {
    #[prost(string, tag = "1")]
    value: String,
    #[prost(string, optional, tag = "2")]
    #[serde(skip_serializing_if = "Option::is_none")]
    display_name: Option<String>,
    #[prost(bool, optional, tag = "3")]
    #[serde(skip_serializing_if = "Option::is_none")]
    increases_model_cost: Option<bool>,
}

#[derive(Clone, PartialEq, Message, Serialize)]
#[serde(rename_all = "camelCase")]
struct EnumParameter {
    #[prost(message, repeated, tag = "1")]
    #[serde(skip_serializing_if = "Vec::is_empty")]
    values: Vec<EnumParameterValue>,
}

#[derive(Clone, PartialEq, Message, Serialize)]
#[serde(rename_all = "camelCase")]
struct EnumParameterValue {
    #[prost(string, tag = "1")]
    value: String,
    #[prost(string, optional, tag = "2")]
    #[serde(skip_serializing_if = "Option::is_none")]
    display_name: Option<String>,
}

#[derive(Clone, PartialEq, Message, Serialize)]
#[serde(rename_all = "camelCase")]
struct ModelVariant {
    #[prost(message, repeated, tag = "1")]
    #[serde(skip_serializing_if = "Vec::is_empty")]
    parameter_values: Vec<ModelParameterValue>,
    #[prost(string, tag = "2")]
    display_name: String,
    #[prost(bool, tag = "3")]
    is_max_mode: bool,
    #[prost(bool, optional, tag = "4")]
    #[serde(skip_serializing_if = "Option::is_none")]
    is_default_max_config: Option<bool>,
    #[prost(bool, optional, tag = "5")]
    #[serde(skip_serializing_if = "Option::is_none")]
    is_default_non_max_config: Option<bool>,
    #[prost(message, optional, tag = "6")]
    #[serde(skip_serializing_if = "Option::is_none")]
    tooltip_data: Option<TooltipData>,
    #[prost(string, optional, tag = "8")]
    #[serde(skip_serializing_if = "Option::is_none")]
    display_name_outside_picker: Option<String>,
    #[prost(string, optional, tag = "9")]
    #[serde(skip_serializing_if = "Option::is_none")]
    variant_string_representation: Option<String>,
    #[prost(string, optional, tag = "11")]
    #[serde(skip_serializing_if = "Option::is_none")]
    legacy_slug: Option<String>,
}

#[derive(Clone, PartialEq, Message, Serialize)]
#[serde(rename_all = "camelCase")]
struct ModelParameterValue {
    #[prost(string, tag = "1")]
    id: String,
    #[prost(string, tag = "2")]
    value: String,
}

/// Modeled from `aiserver.v1.AvailableModelsResponse.ModelPickerBadge` so the
/// wire schema stays complete, but local plugin models never send one.
#[derive(Clone, PartialEq, Message, Serialize)]
#[serde(rename_all = "camelCase")]
struct ModelPickerBadge {
    #[prost(string, tag = "1")]
    label: String,
    #[prost(int32, tag = "2")]
    variant: i32,
    #[prost(bool, tag = "3")]
    dismiss_on_selection: bool,
}

#[derive(Clone, PartialEq, Message, Serialize)]
#[serde(rename_all = "camelCase")]
struct AvailableModelVendor {
    #[prost(int32, tag = "1")]
    id: i32,
    #[prost(string, tag = "2")]
    display_name: String,
}

#[derive(Clone, PartialEq, Message)]
struct UsableModelsAddition {
    #[prost(message, repeated, tag = "1")]
    models: Vec<agent::ModelDetails>,
}

#[derive(Clone, PartialEq, Message)]
struct DefaultModelResponse {
    #[prost(string, tag = "1")]
    model: String,
    #[prost(string, tag = "2")]
    thinking_model: String,
    #[prost(bool, tag = "3")]
    max_mode: bool,
    #[prost(string, tag = "4")]
    next_default_set_date: String,
}

#[derive(Clone, PartialEq, Message)]
struct DefaultModelNudgeDataResponse {
    #[prost(string, tag = "1")]
    nudge_date: String,
    #[prost(bool, tag = "2")]
    should_default_switch_on_new_chat: bool,
    #[prost(string, repeated, tag = "3")]
    models_with_no_default_switch: Vec<String>,
    #[prost(string, tag = "4")]
    conversion_model_override: String,
}

/// The catalog settings the picker publishes: the preset marked default plus
/// optional BYOK models used for local Auto-Review and commit message generation.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CatalogState {
    #[serde(default)]
    default_context: ContextPreset,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    auto_review_model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    auto_review_reasoning_effort: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    commit_message_model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    commit_message_reasoning_effort: Option<String>,
    #[serde(default)]
    ask_question: AskQuestionSettings,
    #[serde(default)]
    subagent_mode: SubagentMode,
    /// When true, Cursor's picker lists only this app's models (no official
    /// subscription models, and Auto is hidden).
    #[serde(default)]
    hide_official_models: bool,
}

/// The app's model picker settings, persisted next to the takeover state.
/// `RwLock` because every catalog RPC reads it and one settings call writes it.
#[derive(Debug)]
pub struct CatalogSettings {
    path: PathBuf,
    state: RwLock<CatalogState>,
    auto_review_tx: watch::Sender<Option<String>>,
    ask_question_tx: watch::Sender<AskQuestionSettings>,
    subagent_mode_tx: watch::Sender<SubagentMode>,
}

fn normalize_optional_model(model: Option<String>) -> Option<String> {
    model
        .map(|id| id.trim().to_owned())
        .filter(|id| !id.is_empty())
}

pub(crate) fn normalize_optional_effort(effort: Option<String>) -> Option<String> {
    let effort = effort?.trim().to_ascii_lowercase();
    EFFORTS
        .iter()
        .any(|(value, _)| *value == effort)
        .then_some(effort)
}

impl CatalogSettings {
    /// Loads the picker settings from the app's data directory.
    ///
    /// # Errors
    ///
    /// Fails when `~/.cursor-byok-next` cannot be resolved.
    pub fn managed() -> Result<Self> {
        Ok(Self::at(crate::storage::data_dir()?.join("catalog.json")))
    }

    /// A settings store over an explicit file, for tests. A missing or unreadable
    /// file means the default preset: the picker setting is cosmetic and must
    /// never keep Cursor from getting a model list.
    #[must_use]
    pub fn at(path: PathBuf) -> Self {
        let mut state = match fs::read_to_string(&path) {
            Ok(data) => match serde_json::from_str::<CatalogState>(&data) {
                Ok(state) => state,
                Err(error) => {
                    tracing::warn!(
                        %error,
                        path = %path.display(),
                        "catalog.json is not valid JSON; using the default context preset"
                    );
                    CatalogState::default()
                }
            },
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => CatalogState::default(),
            Err(error) => {
                tracing::warn!(
                    %error,
                    path = %path.display(),
                    "cannot read catalog.json; using the default context preset"
                );
                CatalogState::default()
            }
        };
        state.auto_review_model = normalize_optional_model(state.auto_review_model);
        state.auto_review_reasoning_effort =
            normalize_optional_effort(state.auto_review_reasoning_effort);
        state.commit_message_model = normalize_optional_model(state.commit_message_model);
        state.commit_message_reasoning_effort =
            normalize_optional_effort(state.commit_message_reasoning_effort);
        state.ask_question = state.ask_question.normalize();
        let (auto_review_tx, _) = watch::channel(state.auto_review_model.clone());
        let (ask_question_tx, _) = watch::channel(state.ask_question.clone());
        let (subagent_mode_tx, _) = watch::channel(state.subagent_mode);
        Self {
            path,
            state: RwLock::new(state),
            auto_review_tx,
            ask_question_tx,
            subagent_mode_tx,
        }
    }

    /// The preset the picker marks default.
    pub fn default_context(&self) -> ContextPreset {
        self.state.read().default_context
    }

    /// The configured BYOK model id (`custom:<provider>/<model>`) for local
    /// Auto-Review classification, or `None` when disabled.
    pub fn auto_review_model(&self) -> Option<String> {
        self.state.read().auto_review_model.clone()
    }

    /// Optional reasoning effort override for local Auto-Review classification
    /// (`"low"`, `"medium"`, `"high"`, `"xhigh"`, `"max"`), or `None` for the
    /// provider's default.
    pub fn auto_review_reasoning_effort(&self) -> Option<String> {
        self.state.read().auto_review_reasoning_effort.clone()
    }

    /// The configured BYOK model id (`custom:<provider>/<model>`) for local
    /// Git commit message generation, or `None` when disabled.
    pub fn commit_message_model(&self) -> Option<String> {
        self.state.read().commit_message_model.clone()
    }

    /// Optional reasoning effort override for local Git commit message
    /// generation, or `None` for the provider's default.
    pub fn commit_message_reasoning_effort(&self) -> Option<String> {
        self.state.read().commit_message_reasoning_effort.clone()
    }

    /// Live subscription to the selected Auto-Review model id.
    pub fn subscribe_auto_review(&self) -> watch::Receiver<Option<String>> {
        self.auto_review_tx.subscribe()
    }

    /// The configured `AskQuestion` tool policy for the local loop.
    pub fn ask_question(&self) -> AskQuestionSettings {
        self.state.read().ask_question.clone()
    }

    /// Live subscription to the `AskQuestion` tool policy.
    pub fn subscribe_ask_question(&self) -> watch::Receiver<AskQuestionSettings> {
        self.ask_question_tx.subscribe()
    }

    /// The configured subagent execution mode for the local loop.
    pub fn subagent_mode(&self) -> SubagentMode {
        self.state.read().subagent_mode
    }

    /// Live subscription to the subagent execution mode.
    pub fn subscribe_subagent_mode(&self) -> watch::Receiver<SubagentMode> {
        self.subagent_mode_tx.subscribe()
    }

    /// Whether Cursor's picker should omit official subscription models.
    pub fn hide_official_models(&self) -> bool {
        self.official_models() == OfficialModels::Hidden
    }

    fn official_models(&self) -> OfficialModels {
        if self.state.read().hide_official_models {
            OfficialModels::Hidden
        } else {
            OfficialModels::Shown
        }
    }

    /// Remembers the preset, atomically, keeping it only once the write landed.
    ///
    /// # Errors
    ///
    /// Fails when the directory cannot be created, the state cannot be
    /// serialized, or the file cannot be written.
    pub fn set_default_context(&self, preset: ContextPreset) -> Result<()> {
        self.update_state(|state| state.default_context = preset)
    }

    /// Saves the BYOK model used for Auto-Review classification, or `None` to
    /// turn local Auto-Review off and forward upstream.
    ///
    /// # Errors
    ///
    /// Fails when the directory cannot be created, the state cannot be
    /// serialized, or the file cannot be written.
    pub fn set_auto_review_model(&self, model: Option<String>) -> Result<()> {
        let normalized = normalize_optional_model(model);
        self.update_state(|state| state.auto_review_model.clone_from(&normalized))?;
        let _ = self.auto_review_tx.send(normalized);
        Ok(())
    }

    /// Saves the reasoning effort override for local Auto-Review classification,
    /// or `None` to omit reasoning parameters and use the provider's default.
    ///
    /// # Errors
    ///
    /// Fails when the directory cannot be created, the state cannot be
    /// serialized, or the file cannot be written.
    pub fn set_auto_review_reasoning_effort(&self, effort: Option<String>) -> Result<()> {
        let normalized = normalize_optional_effort(effort);
        self.update_state(|state| state.auto_review_reasoning_effort = normalized)
    }

    /// Saves the BYOK model used for local Git commit message generation, or
    /// `None` to turn local generation off and forward upstream.
    ///
    /// # Errors
    ///
    /// Fails when the directory cannot be created, the state cannot be
    /// serialized, or the file cannot be written.
    pub fn set_commit_message_model(&self, model: Option<String>) -> Result<()> {
        let normalized = normalize_optional_model(model);
        self.update_state(|state| state.commit_message_model = normalized)
    }

    /// Saves the reasoning effort override for local Git commit message
    /// generation, or `None` to omit reasoning parameters and use the
    /// provider's default.
    ///
    /// # Errors
    ///
    /// Fails when the directory cannot be created, the state cannot be
    /// serialized, or the file cannot be written.
    pub fn set_commit_message_reasoning_effort(&self, effort: Option<String>) -> Result<()> {
        let normalized = normalize_optional_effort(effort);
        self.update_state(|state| state.commit_message_reasoning_effort = normalized)
    }

    /// Saves the `AskQuestion` tool policy and broadcasts it to future local runs.
    ///
    /// # Errors
    ///
    /// Fails when the directory cannot be created, the state cannot be
    /// serialized, or the file cannot be written.
    pub fn set_ask_question(&self, config: AskQuestionSettings) -> Result<()> {
        let normalized = config.normalize();
        self.update_state(|state| state.ask_question.clone_from(&normalized))?;
        let _ = self.ask_question_tx.send(normalized);
        Ok(())
    }

    /// Saves the subagent execution mode and broadcasts it to future local runs.
    ///
    /// # Errors
    ///
    /// Fails when the directory cannot be created, the state cannot be
    /// serialized, or the file cannot be written.
    pub fn set_subagent_mode(&self, mode: SubagentMode) -> Result<()> {
        self.update_state(|state| state.subagent_mode = mode)?;
        let _ = self.subagent_mode_tx.send(mode);
        Ok(())
    }

    /// Saves whether Cursor's picker omits official subscription models.
    /// Catalog handlers read the same instance on the next RPC; Cursor has to
    /// refresh the picker to see the change.
    ///
    /// # Errors
    ///
    /// Fails when the directory cannot be created, the state cannot be
    /// serialized, or the file cannot be written.
    pub(crate) fn set_official_models(&self, models: OfficialModels) -> Result<()> {
        self.update_state(|state| state.hide_official_models = models.hidden())
    }

    pub(crate) fn export_state(&self) -> CatalogState {
        self.state.read().clone()
    }

    pub(crate) fn replace_state(&self, mut next: CatalogState) -> Result<()> {
        next.auto_review_model = normalize_optional_model(next.auto_review_model);
        next.auto_review_reasoning_effort =
            normalize_optional_effort(next.auto_review_reasoning_effort);
        next.commit_message_model = normalize_optional_model(next.commit_message_model);
        next.commit_message_reasoning_effort =
            normalize_optional_effort(next.commit_message_reasoning_effort);
        next.ask_question = next.ask_question.normalize();
        let auto_review = next.auto_review_model.clone();
        let ask_question = next.ask_question.clone();
        let subagent_mode = next.subagent_mode;
        self.update_state(|state| *state = next)?;
        let _ = self.auto_review_tx.send(auto_review);
        let _ = self.ask_question_tx.send(ask_question);
        let _ = self.subagent_mode_tx.send(subagent_mode);
        Ok(())
    }

    fn update_state(&self, mutate: impl FnOnce(&mut CatalogState)) -> Result<()> {
        let mut state = self.state.read().clone();
        mutate(&mut state);
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut data = serde_json::to_vec_pretty(&state)?;
        data.push(b'\n');
        crate::storage::write(&self.path, &data)?;
        *self.state.write() = state;
        Ok(())
    }
}

/// The one picker-settings instance of this process.
///
/// The backend answers Cursor's catalog RPCs from it and the settings screen
/// writes it, so both sides must observe the same in-memory state instead of
/// two readers of one file disagreeing until the next launch.
static SHARED: std::sync::OnceLock<Arc<CatalogSettings>> = std::sync::OnceLock::new();

/// The process-wide settings, loaded on first use.
///
/// # Errors
///
/// Fails the first time when `~/.cursor-byok-next` cannot be resolved.
pub fn shared_settings() -> Result<Arc<CatalogSettings>> {
    if let Some(settings) = SHARED.get() {
        return Ok(Arc::clone(settings));
    }
    let settings = Arc::new(CatalogSettings::managed()?);
    Ok(Arc::clone(SHARED.get_or_init(|| settings)))
}

/// Merges the configured local models into Cursor's `AvailableModels`, falling back to the local catalog when upstream fails.
pub async fn available_models(
    Extension(providers): Extension<ProviderStore>,
    Extension(proxy): Extension<CursorProxy>,
    Extension(settings): Extension<Arc<CatalogSettings>>,
    request: Request<Body>,
) -> Result<Response<Body>> {
    let local_models = providers.configured_models();
    tracing::info!(
        local_model_count = local_models.len(),
        "appending local models to Cursor AvailableModels"
    );
    let default_context = settings.default_context();
    let smart_mode = if settings
        .auto_review_model()
        .as_deref()
        .is_some_and(|id| providers.auto_review_model(id).is_some())
    {
        SmartModeClassifier::Supported
    } else {
        SmartModeClassifier::Off
    };
    let official_models = settings.official_models();
    let addition =
        available_models_addition(&local_models, default_context, smart_mode, official_models);
    let format = super::ConnectFormat::from_headers(request.headers());
    if official_models == OfficialModels::Hidden {
        tracing::info!("hiding Cursor official models; publishing local catalog only");
        return match format {
            super::ConnectFormat::Json => super::json_response(&addition),
            super::ConnectFormat::Proto => {
                Ok(super::proto_bytes_response(addition.encode_to_vec()))
            }
        };
    }
    match proxy::forward_buffered(&proxy, request).await {
        Ok(upstream) => match format {
            super::ConnectFormat::Json => merge_json_response(upstream, &addition),
            super::ConnectFormat::Proto => merge_response(upstream, addition.encode_to_vec()),
        },
        Err(error) => {
            tracing::warn!(%error, "Cursor AvailableModels upstream unavailable; using local catalog");
            match format {
                super::ConnectFormat::Json => super::json_response(&addition),
                super::ConnectFormat::Proto => {
                    Ok(super::proto_bytes_response(addition.encode_to_vec()))
                }
            }
        }
    }
}

/// Merges the configured local models into `GetUsableModels`, which is what the CLI reads.
pub async fn usable_models(
    Extension(providers): Extension<ProviderStore>,
    Extension(proxy): Extension<CursorProxy>,
    Extension(settings): Extension<Arc<CatalogSettings>>,
    request: Request<Body>,
) -> Result<Response<Body>> {
    let local_models = providers.configured_models();
    tracing::info!(
        local_model_count = local_models.len(),
        "appending local models to Cursor GetUsableModels"
    );
    let local = usable_models_addition(&local_models).encode_to_vec();
    if settings.official_models() == OfficialModels::Hidden {
        tracing::info!("hiding Cursor official models; publishing local GetUsableModels only");
        return Ok(super::proto_bytes_response(local));
    }
    match proxy::forward_buffered(&proxy, request).await {
        Ok(upstream) => merge_response(upstream, local),
        Err(error) => {
            tracing::warn!(%error, "Cursor GetUsableModels upstream unavailable; using local catalog");
            Ok(super::proto_bytes_response(local))
        }
    }
}

/// Answers `GetDefaultModelForCli` with the first configured local model.
pub async fn default_model_for_cli(
    Extension(providers): Extension<ProviderStore>,
) -> Result<Response<Body>> {
    let local_models = providers.configured_models();
    Ok(super::proto_bytes_response(
        agent::GetDefaultModelForCliResponse {
            model: local_models.first().map(usable_plugin_model),
        }
        .encode_to_vec(),
    ))
}

/// Answers `GetDefaultModel` with the first configured local model, as its own thinking model.
pub async fn default_model(
    Extension(providers): Extension<ProviderStore>,
) -> Result<Response<Body>> {
    let local_models = providers.configured_models();
    let model = local_models
        .first()
        .map(|model| model.id.clone())
        .unwrap_or_default();
    Ok(super::proto_bytes_response(
        DefaultModelResponse {
            thinking_model: model.clone(),
            model,
            max_mode: false,
            next_default_set_date: String::new(),
        }
        .encode_to_vec(),
    ))
}

/// Answers `GetDefaultModelNudgeData`: no nudge, and every local model exempt from a default switch.
pub async fn default_model_nudge(
    Extension(providers): Extension<ProviderStore>,
) -> Result<Response<Body>> {
    let local_models = providers.configured_models();
    Ok(super::proto_bytes_response(
        DefaultModelNudgeDataResponse {
            nudge_date: "0".into(),
            should_default_switch_on_new_chat: false,
            models_with_no_default_switch: local_models
                .iter()
                .map(|model| model.id.clone())
                .collect(),
            conversion_model_override: String::new(),
        }
        .encode_to_vec(),
    ))
}

fn merge_response(upstream: proxy::BufferedResponse, extra: Vec<u8>) -> Result<Response<Body>> {
    if !upstream.status.is_success() {
        tracing::warn!(status = %upstream.status, "Cursor model catalog upstream rejected request; using local catalog");
        return Ok(super::proto_bytes_response(extra));
    }
    let body = protocol::rewrite_unary(&upstream.body, "model catalog", |payload| {
        let mut merged = Vec::with_capacity(payload.len() + extra.len());
        merged.extend_from_slice(payload);
        merged.extend_from_slice(&extra);
        Ok(merged)
    })?;
    Ok(upstream.with_body(body))
}

fn merge_json_response(
    upstream: proxy::BufferedResponse,
    addition: &AvailableModelsAddition,
) -> Result<Response<Body>> {
    if !upstream.status.is_success() {
        tracing::warn!(status = %upstream.status, "Cursor model catalog upstream rejected JSON request; using local catalog");
        return super::json_response(addition);
    }
    let Ok(merged) = merge_json_catalog(&upstream.body, addition) else {
        tracing::warn!("Cursor model catalog upstream JSON was invalid; using local catalog");
        return super::json_response(addition);
    };
    Ok(upstream.with_body(merged.into()))
}

fn merge_json_catalog(upstream_body: &[u8], addition: &AvailableModelsAddition) -> Result<Vec<u8>> {
    let mut root: serde_json::Value = serde_json::from_slice(upstream_body)?;
    let Some(root_map) = root.as_object_mut() else {
        return Err(crate::Error::Protocol(
            "AvailableModels JSON response must be an object".into(),
        ));
    };
    let serde_json::Value::Object(mut extra) = serde_json::to_value(addition)? else {
        return Ok(serde_json::to_vec(&root)?);
    };
    for key in ["modelNames", "models"] {
        if let Some(serde_json::Value::Array(items)) = extra.remove(key) {
            let entry = root_map
                .entry(key)
                .or_insert_with(|| serde_json::Value::Array(Vec::new()));
            if let Some(target) = entry.as_array_mut() {
                target.extend(items);
            } else {
                *entry = serde_json::Value::Array(items);
            }
        }
    }
    for (key, value) in extra {
        root_map.insert(key, value);
    }
    Ok(serde_json::to_vec(&root)?)
}

/// Whether a variant turns on the "Fast" cost tier.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FastMode {
    Off,
    On,
}

impl FastMode {
    const ALL: [Self; 2] = [Self::Off, Self::On];

    const fn is_on(self) -> bool {
        matches!(self, Self::On)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SmartModeClassifier {
    Off,
    Supported,
}

impl SmartModeClassifier {
    const fn wire_value(self) -> Option<bool> {
        match self {
            Self::Off => None,
            Self::Supported => Some(true),
        }
    }
}

/// Whether Cursor's picker includes the official subscription catalog.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum OfficialModels {
    Shown,
    Hidden,
}

impl OfficialModels {
    const fn hidden(self) -> bool {
        matches!(self, Self::Hidden)
    }
}

fn available_models_addition(
    local_models: &[CatalogModel],
    default_context: ContextPreset,
    smart_mode: SmartModeClassifier,
    official_models: OfficialModels,
) -> AvailableModelsAddition {
    let local_only = official_models.hidden();
    AvailableModelsAddition {
        model_names: local_models.iter().map(|model| model.id.clone()).collect(),
        models: local_models
            .iter()
            .map(|model| available_plugin_model(model, default_context, smart_mode))
            .collect(),
        use_model_parameters: local_only,
        display_configuration: local_only.then_some(ModelPickerDisplayConfiguration {
            routed_model_view_config: Some(RoutedModelViewConfig {
                hide_routed_model_view: Some(true),
            }),
        }),
    }
}

fn usable_models_addition(local_models: &[CatalogModel]) -> UsableModelsAddition {
    UsableModelsAddition {
        models: local_models.iter().map(usable_plugin_model).collect(),
    }
}

fn available_plugin_model(
    model: &CatalogModel,
    default_context: ContextPreset,
    smart_mode: SmartModeClassifier,
) -> AvailableModel {
    let tooltip = TooltipData {
        markdown_content: model.description.clone(),
    };
    let variants = model_variants(model, &tooltip, default_context);
    let legacy_slugs = variants
        .iter()
        .filter_map(|variant| variant.legacy_slug.clone())
        .collect();
    AvailableModel {
        name: model.id.clone(),
        default_on: true,
        supports_agent: Some(true),
        degradation_status: Some(DEGRADATION_NONE),
        tooltip_data: Some(tooltip.clone()),
        supports_thinking: Some(true),
        supports_images: Some(model.images),
        supports_max_mode: Some(false),
        client_display_name: Some(model.display_name.clone()),
        server_model_name: Some(model.id.clone()),
        supports_non_max_mode: Some(true),
        tooltip_data_for_max_mode: Some(tooltip),
        is_recommended_for_background_composer: Some(false),
        supports_plan_mode: Some(true),
        inputbox_short_model_name: Some(model.display_name.clone()),
        supports_sandboxing: Some(true),
        supports_cmd_k: Some(false),
        parameter_definitions: model_parameters(model),
        variants,
        legacy_slugs,
        named_model_section_index: Some(NAMED_MODEL_SECTION),
        vendor_name: Some(model.provider_type.clone()),
        vendor: Some(AvailableModelVendor {
            id: VENDOR_ID_BYOK,
            display_name: model.provider_type.clone(),
        }),
        supports_smart_mode_classifier: smart_mode.wire_value(),
        model_picker_badges: Vec::new(),
    }
}

fn model_parameters(model: &CatalogModel) -> Vec<ModelParameterDefinition> {
    let mut parameters = vec![ModelParameterDefinition {
        id: "context".into(),
        name: "Context".into(),
        markdown_tooltip: Some("Context size used to trigger conversation compaction.".into()),
        parameter_type: Some(ModelParameterType {
            boolean_parameter: None,
            enum_parameter: Some(EnumParameter {
                values: allowed_contexts(model)
                    .into_iter()
                    .map(|choice| EnumParameterValue {
                        value: choice.value().into(),
                        display_name: Some(choice.label().into()),
                    })
                    .collect(),
            }),
        }),
        is_cycleable_by_hotkey: Some(false),
    }];
    // Cursor only shows the effort picker when the model declares the parameter,
    // so every local model advertises it, narrowed to the levels it offers.
    parameters.push(ModelParameterDefinition {
        id: "reasoning".into(),
        name: "Effort".into(),
        markdown_tooltip: Some("Effort the model uses to generate its response.".into()),
        parameter_type: Some(ModelParameterType {
            boolean_parameter: None,
            enum_parameter: Some(EnumParameter {
                values: allowed_efforts(model)
                    .into_iter()
                    .map(|(value, display_name)| EnumParameterValue {
                        value: value.into(),
                        display_name: Some(display_name.into()),
                    })
                    .collect(),
            }),
        }),
        is_cycleable_by_hotkey: Some(true),
    });
    let mut fast_values = vec![BooleanParameterValue {
        value: "false".into(),
        display_name: None,
        increases_model_cost: None,
    }];
    if model.fast {
        fast_values.push(BooleanParameterValue {
            value: "true".into(),
            display_name: Some("Fast".into()),
            increases_model_cost: Some(true),
        });
    }
    parameters.push(ModelParameterDefinition {
        id: "fast".into(),
        name: "Fast".into(),
        markdown_tooltip: Some("Significantly faster but consumes more usage".into()),
        parameter_type: Some(ModelParameterType {
            boolean_parameter: Some(BooleanParameter {
                values: fast_values,
            }),
            enum_parameter: None,
        }),
        is_cycleable_by_hotkey: Some(false),
    });
    parameters
}

/// The context choices the picker offers for a model.
///
/// The presets that fit the model's window come first. When that window is not
/// one of them, it follows as the picker's custom row, so the fullest size the
/// model accepts stays selectable (a 922K model gets `922K (Custom)`).
fn allowed_contexts(model: &CatalogModel) -> Vec<ContextChoice> {
    let mut choices: Vec<ContextChoice> = ContextPreset::ALL
        .into_iter()
        .filter(|preset| {
            model
                .context_window
                .is_none_or(|tokens| preset.tokens() <= tokens)
        })
        .map(ContextChoice::preset)
        .collect();
    if let Some(tokens) = model.context_window
        && !ContextPreset::ALL
            .iter()
            .any(|preset| preset.tokens() == tokens)
    {
        choices.push(ContextChoice::window(tokens));
    }
    choices
}

/// The reasoning levels a model offers, in the picker's canonical order.
fn allowed_efforts(model: &CatalogModel) -> Vec<(&'static str, &'static str)> {
    let Some(efforts) = model.efforts.as_ref() else {
        return EFFORTS.to_vec();
    };
    let allowed: Vec<(&'static str, &'static str)> = EFFORTS
        .iter()
        .copied()
        .filter(|(value, _)| efforts.iter().any(|effort| effort == value))
        .collect();
    if allowed.is_empty() {
        EFFORTS.to_vec()
    } else {
        allowed
    }
}

/// The naming context shared by every variant of one model.
struct VariantLabels<'a> {
    name: &'a str,
    display_name: &'a str,
    context: &'a ContextChoice,
    /// The preset marked default; its variant carries the bare model name.
    default_context: ContextPreset,
    /// The effort marked default (`"high"`, or the first offered level when excluded).
    default_effort: &'a str,
}

/// The two axes a variant selects on: reasoning effort and the Fast tier.
#[derive(Clone, Copy)]
struct VariantSelection<'a> {
    effort: (&'a str, &'a str),
    fast: FastMode,
}

fn model_variants(
    model: &CatalogModel,
    tooltip: &TooltipData,
    default_context: ContextPreset,
) -> Vec<ModelVariant> {
    let contexts = allowed_contexts(model);
    let efforts = allowed_efforts(model);
    let default_effort = if efforts.iter().any(|(value, _)| *value == "high") {
        "high"
    } else {
        efforts.first().map_or("high", |(value, _)| *value)
    };
    let fast_modes: Vec<FastMode> = if model.fast {
        FastMode::ALL.to_vec()
    } else {
        vec![FastMode::Off]
    };
    let mut variants = Vec::with_capacity(contexts.len() * efforts.len() * fast_modes.len());
    for context in &contexts {
        let labels = VariantLabels {
            name: &model.id,
            display_name: &model.display_name,
            context,
            default_context,
            default_effort,
        };
        for effort in &efforts {
            for fast in &fast_modes {
                variants.push(model_variant(
                    &labels,
                    tooltip,
                    VariantSelection {
                        effort: *effort,
                        fast: *fast,
                    },
                ));
            }
        }
    }
    variants
}

fn model_variant(
    labels: &VariantLabels<'_>,
    tooltip: &TooltipData,
    selection: VariantSelection<'_>,
) -> ModelVariant {
    let VariantLabels {
        name,
        display_name,
        context,
        default_context,
        default_effort,
    } = *labels;
    let VariantSelection { effort, fast } = selection;
    let (effort, effort_name) = effort;
    let preset = context;
    let context = preset.value();
    let fast = fast.is_on();
    let mut suffix = Vec::with_capacity(3);
    if preset.tokens() != default_context.tokens() {
        suffix.push(preset.label());
    }
    suffix.push(effort_name);
    if fast {
        suffix.push("Fast");
    }
    let suffix = suffix.join(" ");
    let display_name = if suffix.is_empty() {
        display_name.to_owned()
    } else {
        format!(
            "{display_name} <span style=\"color: var(--cursor-text-tertiary);\">{suffix}</span>"
        )
    };
    let is_default =
        preset.tokens() == default_context.tokens() && !fast && effort == default_effort;
    let parameter_values = vec![
        ModelParameterValue {
            id: "context".into(),
            value: context.into(),
        },
        ModelParameterValue {
            id: "reasoning".into(),
            value: effort.into(),
        },
        ModelParameterValue {
            id: "fast".into(),
            value: fast.to_string(),
        },
    ];
    ModelVariant {
        parameter_values,
        display_name: display_name.clone(),
        is_max_mode: false,
        is_default_max_config: is_default.then_some(true),
        is_default_non_max_config: is_default.then_some(true),
        tooltip_data: Some(tooltip.clone()),
        display_name_outside_picker: Some(display_name),
        variant_string_representation: Some(format!(
            "{name}[context={context},reasoning={effort},fast={fast}]"
        )),
        legacy_slug: Some(format!(
            "{name}-{context}-{effort}{}",
            if fast { "-fast" } else { "" }
        )),
    }
}

fn cli_local_model_credentials() -> agent::model_details::Credentials {
    agent::model_details::Credentials::ApiKeyCredentials(agent::ApiKeyCredentials {
        api_key: CLI_LOCAL_MODEL_API_KEY.into(),
        base_url: None,
    })
}

fn usable_plugin_model(model: &CatalogModel) -> agent::ModelDetails {
    agent::ModelDetails {
        model_id: model.id.clone(),
        display_model_id: model.id.clone(),
        display_name: model.display_name.clone(),
        display_name_short: model.display_name.clone(),
        thinking_details: Some(agent::ThinkingDetails::default()),
        credentials: Some(cli_local_model_credentials()),
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn descriptor() -> CatalogModel {
        CatalogModel {
            id: "custom:test/model".into(),
            model_id: "model".into(),
            display_name: "Plugin Model".into(),
            description: None,
            provider_type: "test".into(),
            max_output_tokens: None,
            images: false,
            context_window: None,
            efforts: None,
            fast: true,
        }
    }

    #[test]
    fn cli_plugin_model_details_use_local_routing_credentials() {
        let details = usable_plugin_model(&descriptor());
        assert_eq!(details.model_id, "custom:test/model");
        let agent::model_details::Credentials::ApiKeyCredentials(credentials) =
            details.credentials.expect("API credentials")
        else {
            panic!("expected API key credentials");
        };
        assert_eq!(credentials.api_key, CLI_LOCAL_MODEL_API_KEY);
        assert_eq!(credentials.base_url, None);
    }

    #[test]
    fn every_preset_is_offered_whatever_the_default_is() {
        let model =
            available_plugin_model(&descriptor(), ContextPreset::M1, SmartModeClassifier::Off);
        let context = model
            .parameter_definitions
            .iter()
            .find(|parameter| parameter.id == "context")
            .expect("context parameter");
        let values: Vec<&str> = context
            .parameter_type
            .as_ref()
            .and_then(|parameter_type| parameter_type.enum_parameter.as_ref())
            .expect("context enum")
            .values
            .iter()
            .map(|value| value.value.as_str())
            .collect();
        assert_eq!(values, ["200k", "356k", "500k", "800k", "1m"]);
        assert_eq!(
            model.variants.len(),
            ContextPreset::ALL.len() * EFFORTS.len() * FastMode::ALL.len()
        );
    }

    fn parameter_values(model: &AvailableModel, parameter: &str) -> Vec<String> {
        let Some(parameter_type) = model
            .parameter_definitions
            .iter()
            .find(|definition| definition.id == parameter)
            .and_then(|definition| definition.parameter_type.as_ref())
        else {
            return Vec::new();
        };
        if let Some(enum_parameter) = parameter_type.enum_parameter.as_ref() {
            return enum_parameter
                .values
                .iter()
                .map(|value| value.value.clone())
                .collect();
        }
        parameter_type
            .boolean_parameter
            .as_ref()
            .map(|boolean| {
                boolean
                    .values
                    .iter()
                    .map(|value| value.value.clone())
                    .collect()
            })
            .unwrap_or_default()
    }

    #[test]
    fn model_limits_narrow_context_efforts_and_fast_variants() {
        let mut model = descriptor();
        model.context_window = Some(356_000);
        model.efforts = Some(vec!["low".into(), "high".into()]);
        model.fast = false;
        let available =
            available_plugin_model(&model, ContextPreset::K200, SmartModeClassifier::Off);
        assert_eq!(parameter_values(&available, "context"), ["200k", "356k"]);
        assert_eq!(parameter_values(&available, "reasoning"), ["low", "high"]);
        assert_eq!(parameter_values(&available, "fast"), ["false"]);
        assert_eq!(available.variants.len(), 2 * 2);
        assert!(
            available
                .variants
                .iter()
                .all(|variant| !variant.display_name.contains("Fast"))
        );

        let unlimited =
            available_plugin_model(&descriptor(), ContextPreset::K200, SmartModeClassifier::Off);
        assert_eq!(unlimited.variants.len(), ContextPreset::ALL.len() * 5 * 2);
    }

    fn parameter_labels(model: &AvailableModel, parameter: &str) -> Vec<String> {
        model
            .parameter_definitions
            .iter()
            .find(|definition| definition.id == parameter)
            .and_then(|definition| definition.parameter_type.as_ref())
            .and_then(|parameter_type| parameter_type.enum_parameter.as_ref())
            .map(|enum_parameter| {
                enum_parameter
                    .values
                    .iter()
                    .filter_map(|value| value.display_name.clone())
                    .collect()
            })
            .unwrap_or_default()
    }

    #[test]
    fn a_window_that_is_no_preset_is_offered_as_its_own_custom_choice() {
        let mut model = descriptor();
        model.context_window = Some(922_000);
        let available =
            available_plugin_model(&model, ContextPreset::K200, SmartModeClassifier::Off);
        assert_eq!(
            parameter_values(&available, "context"),
            ["200k", "356k", "500k", "800k", "922000"]
        );
        assert_eq!(
            parameter_labels(&available, "context"),
            ["200K", "356K", "500K", "800K", "922K (Custom)"]
        );
        let custom = available
            .variants
            .iter()
            .find(|variant| {
                variant
                    .parameter_values
                    .iter()
                    .any(|value| value.id == "context" && value.value == "922000")
                    && variant.display_name.contains("High")
                    && !variant.display_name.contains("Fast")
            })
            .expect("the custom window keeps its own variants");
        assert!(custom.display_name.contains("922K (Custom)"), "{custom:?}");
        assert_eq!(
            available.variants.len(),
            5 * EFFORTS.len() * FastMode::ALL.len()
        );
    }

    #[test]
    fn a_window_below_every_preset_is_offered_alone() {
        let mut model = descriptor();
        model.context_window = Some(100_000);
        let available =
            available_plugin_model(&model, ContextPreset::K200, SmartModeClassifier::Off);
        assert_eq!(parameter_values(&available, "context"), ["100000"]);
        assert_eq!(parameter_labels(&available, "context"), ["100K (Custom)"]);
    }

    #[test]
    fn a_window_that_is_a_preset_is_not_offered_twice() {
        let mut model = descriptor();
        model.context_window = Some(800_000);
        let available =
            available_plugin_model(&model, ContextPreset::K800, SmartModeClassifier::Off);
        assert_eq!(
            parameter_values(&available, "context"),
            ["200k", "356k", "500k", "800k"]
        );
        assert_eq!(
            parameter_labels(&available, "context"),
            ["200K", "356K", "500K", "800K"]
        );
    }

    #[test]
    fn the_chosen_preset_is_the_preselected_variant_and_loses_its_suffix() {
        let model =
            available_plugin_model(&descriptor(), ContextPreset::K500, SmartModeClassifier::Off);
        let default_variants: Vec<&ModelVariant> = model
            .variants
            .iter()
            .filter(|variant| variant.is_default_non_max_config == Some(true))
            .collect();
        assert_eq!(default_variants.len(), 1, "exactly one variant is default");
        let preselected = default_variants[0];
        assert!(
            preselected
                .parameter_values
                .iter()
                .any(|value| value.id == "context" && value.value == "500k"),
            "the default variant carries the chosen preset"
        );
        assert!(
            preselected.display_name.starts_with("Plugin Model")
                && preselected.display_name.contains("High")
                && !preselected.display_name.contains("500K"),
            "the default preset is not spelled out in the name: {}",
            preselected.display_name
        );
        let other = model
            .variants
            .iter()
            .find(|variant| {
                variant
                    .parameter_values
                    .iter()
                    .any(|value| value.id == "context" && value.value == "200k")
                    && variant.display_name.contains("High")
                    && !variant.display_name.contains("Fast")
            })
            .expect("the other presets keep their label");
        assert!(other.display_name.contains("200K"), "{other:?}");
        assert_eq!(other.is_default_non_max_config, None);
    }

    #[test]
    fn a_saved_preset_reads_back_and_survives_a_broken_file() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("catalog.json");
        let settings = CatalogSettings::at(path.clone());
        assert_eq!(settings.default_context(), ContextPreset::K200);

        settings.set_default_context(ContextPreset::M1).unwrap();
        assert_eq!(
            CatalogSettings::at(path.clone()).default_context(),
            ContextPreset::M1
        );
        let raw = std::fs::read_to_string(&path).unwrap();
        assert!(raw.contains("\"defaultContext\": \"1m\""), "{raw}");

        std::fs::write(&path, "{ not json").unwrap();
        assert_eq!(
            CatalogSettings::at(path).default_context(),
            ContextPreset::K200,
            "a corrupt file falls back instead of failing the picker"
        );
    }

    #[test]
    fn available_models_includes_enabled_custom_provider_models() {
        let dir = tempfile::tempdir().unwrap();
        let providers = ProviderStore::at(dir.path().join("providers.json")).unwrap();
        let (pid, _) = providers
            .create_provider(
                "acme",
                "https://acme.test/v1",
                crate::providers::ProtocolKind::OpenAiChat,
                Some("main"),
                Some("sk-custom-12345678"),
            )
            .unwrap();
        providers
            .add_models(
                &pid,
                vec![crate::providers::AddModelInput {
                    id: "gpt-5".into(),
                    display_name: "GPT-5".into(),
                    protocol: None,
                    images: true,
                    max_output_tokens: None,
                    ..Default::default()
                }],
            )
            .unwrap();

        let combined = providers.configured_models();
        assert!(combined.iter().any(
            |model| model.id == format!("custom:{pid}/gpt-5") && model.display_name == "GPT-5"
        ));
    }

    #[test]
    fn auto_review_model_persists_normalizes_and_broadcasts() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("catalog.json");
        let settings = CatalogSettings::at(path.clone());
        let rx = settings.subscribe_auto_review();
        assert_eq!(settings.auto_review_model(), None);
        assert_eq!(*rx.borrow(), None);

        settings
            .set_auto_review_model(Some("  custom:acme/gpt-4o-mini  ".into()))
            .unwrap();
        assert_eq!(
            settings.auto_review_model().as_deref(),
            Some("custom:acme/gpt-4o-mini")
        );
        assert_eq!(rx.borrow().as_deref(), Some("custom:acme/gpt-4o-mini"));
        assert_eq!(
            CatalogSettings::at(path).auto_review_model().as_deref(),
            Some("custom:acme/gpt-4o-mini")
        );

        settings.set_auto_review_model(Some("   ".into())).unwrap();
        assert_eq!(settings.auto_review_model(), None);
        assert_eq!(*rx.borrow(), None);
    }

    #[test]
    fn commit_message_model_persists_and_normalizes() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("catalog.json");
        let settings = CatalogSettings::at(path.clone());
        assert_eq!(settings.commit_message_model(), None);

        settings
            .set_commit_message_model(Some("  custom:acme/gpt-4o-mini  ".into()))
            .unwrap();
        assert_eq!(
            settings.commit_message_model().as_deref(),
            Some("custom:acme/gpt-4o-mini")
        );
        assert_eq!(
            CatalogSettings::at(path).commit_message_model().as_deref(),
            Some("custom:acme/gpt-4o-mini")
        );

        settings
            .set_commit_message_model(Some("   ".into()))
            .unwrap();
        assert_eq!(settings.commit_message_model(), None);
    }

    #[test]
    fn reasoning_effort_settings_persist_normalize_and_reject_unknown() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("catalog.json");
        let settings = CatalogSettings::at(path.clone());
        assert_eq!(settings.auto_review_reasoning_effort(), None);
        assert_eq!(settings.commit_message_reasoning_effort(), None);

        settings
            .set_auto_review_reasoning_effort(Some("  LOW  ".into()))
            .unwrap();
        settings
            .set_commit_message_reasoning_effort(Some("xhigh".into()))
            .unwrap();
        assert_eq!(
            settings.auto_review_reasoning_effort().as_deref(),
            Some("low")
        );
        assert_eq!(
            settings.commit_message_reasoning_effort().as_deref(),
            Some("xhigh")
        );

        let reloaded = CatalogSettings::at(path);
        assert_eq!(
            reloaded.auto_review_reasoning_effort().as_deref(),
            Some("low")
        );
        assert_eq!(
            reloaded.commit_message_reasoning_effort().as_deref(),
            Some("xhigh")
        );

        settings
            .set_auto_review_reasoning_effort(Some("bogus".into()))
            .unwrap();
        settings
            .set_commit_message_reasoning_effort(Some("   ".into()))
            .unwrap();
        assert_eq!(settings.auto_review_reasoning_effort(), None);
        assert_eq!(settings.commit_message_reasoning_effort(), None);
    }

    #[test]
    fn ask_question_settings_default_normalize_persist_and_broadcast() {
        use crate::loop_service::{AskQuestionGuidance, AskQuestionMode};

        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("catalog.json");
        let settings = CatalogSettings::at(path.clone());
        let rx = settings.subscribe_ask_question();
        assert_eq!(settings.ask_question(), AskQuestionSettings::default());
        assert_eq!(*rx.borrow(), AskQuestionSettings::default());

        let updated = AskQuestionSettings {
            enabled_modes: vec![
                AskQuestionMode::Multitask,
                AskQuestionMode::Plan,
                AskQuestionMode::Multitask,
            ],
            anti_tool_description: false,
            guidance: AskQuestionGuidance::Full,
            anti_user_rule: true,
            anti_system_reminder: true,
            auto_reject_first: true,
        };
        settings.set_ask_question(updated).unwrap();

        let expected = AskQuestionSettings {
            enabled_modes: vec![AskQuestionMode::Plan, AskQuestionMode::Multitask],
            anti_tool_description: false,
            guidance: AskQuestionGuidance::Full,
            anti_user_rule: true,
            anti_system_reminder: true,
            auto_reject_first: true,
        };
        assert_eq!(settings.ask_question(), expected);
        assert_eq!(*rx.borrow(), expected);
        assert_eq!(CatalogSettings::at(path).ask_question(), expected);
    }

    #[test]
    fn subagent_mode_defaults_persists_and_broadcasts() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("catalog.json");
        let settings = CatalogSettings::at(path.clone());
        let rx = settings.subscribe_subagent_mode();
        assert_eq!(settings.subagent_mode(), SubagentMode::Sync);
        assert_eq!(*rx.borrow(), SubagentMode::Sync);

        settings.set_subagent_mode(SubagentMode::Async).unwrap();
        assert_eq!(settings.subagent_mode(), SubagentMode::Async);
        assert_eq!(*rx.borrow(), SubagentMode::Async);
        assert_eq!(
            CatalogSettings::at(path).subagent_mode(),
            SubagentMode::Async
        );
    }

    #[test]
    fn hide_official_models_defaults_off_and_persists() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("catalog.json");
        let settings = CatalogSettings::at(path.clone());
        assert!(!settings.hide_official_models());

        settings
            .set_official_models(OfficialModels::Hidden)
            .unwrap();
        assert!(settings.hide_official_models());
        let raw = std::fs::read_to_string(&path).unwrap();
        assert!(raw.contains("\"hideOfficialModels\": true"), "{raw}");
        assert!(CatalogSettings::at(path.clone()).hide_official_models());

        settings.set_official_models(OfficialModels::Shown).unwrap();
        assert!(!settings.hide_official_models());
        assert!(!CatalogSettings::at(path).hide_official_models());
    }

    #[test]
    fn available_model_advertises_smart_mode_classifier_only_when_supported() {
        let off =
            available_plugin_model(&descriptor(), ContextPreset::K200, SmartModeClassifier::Off);
        assert_eq!(off.supports_smart_mode_classifier, None);

        let supported = available_plugin_model(
            &descriptor(),
            ContextPreset::K200,
            SmartModeClassifier::Supported,
        );
        assert_eq!(supported.supports_smart_mode_classifier, Some(true));
    }

    #[tokio::test]
    async fn system_one_auto_review_model_enables_classifier_without_entering_catalog() {
        use axum::{Router, body::to_bytes, routing::post};
        use tower::ServiceExt;

        let dir = tempfile::tempdir().unwrap();
        let providers = ProviderStore::at(dir.path().join("providers.json")).unwrap();
        let (pid, _) = providers
            .create_provider(
                "openrouter",
                "https://openrouter.ai/api/v1",
                crate::providers::ProtocolKind::OpenAiChat,
                Some("k1"),
                Some("sk-custom-12345678"),
            )
            .unwrap();
        providers
            .add_models(
                &pid,
                vec![
                    crate::providers::AddModelInput {
                        id: "gpt-5".into(),
                        display_name: "GPT-5".into(),
                        ..Default::default()
                    },
                    crate::providers::AddModelInput {
                        id: "perplexity/pplx-decider-flash-v1.3:free".into(),
                        display_name: "Decider Flash".into(),
                        protocol: Some(crate::providers::ProtocolKind::SystemOne),
                        ..Default::default()
                    },
                ],
            )
            .unwrap();
        let chat_id = format!("custom:{pid}/gpt-5");
        let decider_id = format!("custom:{pid}/perplexity/pplx-decider-flash-v1.3:free");

        let settings = Arc::new(CatalogSettings::at(dir.path().join("catalog.json")));
        settings.set_auto_review_model(Some(decider_id)).unwrap();

        let app = Router::new()
            .route("/catalog", post(available_models))
            .layer(Extension(providers))
            .layer(Extension(CursorProxy::default()))
            .layer(Extension(settings));
        let response = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/catalog")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let bytes = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        let decoded = AvailableModelsAddition::decode(bytes).unwrap();
        assert_eq!(decoded.model_names, vec![chat_id.clone()]);
        assert_eq!(decoded.models.len(), 1);
        assert_eq!(decoded.models[0].name, chat_id);
        assert_eq!(decoded.models[0].supports_smart_mode_classifier, Some(true));
        assert!(!decoded.use_model_parameters);
        assert!(decoded.display_configuration.is_none());
    }

    fn store_with_custom_chat_model() -> (tempfile::TempDir, ProviderStore, String) {
        let dir = tempfile::tempdir().unwrap();
        let providers = ProviderStore::at(dir.path().join("providers.json")).unwrap();
        let (pid, _) = providers
            .create_provider(
                "acme",
                "https://acme.test/v1",
                crate::providers::ProtocolKind::OpenAiChat,
                Some("main"),
                Some("sk-custom-12345678"),
            )
            .unwrap();
        providers
            .add_models(
                &pid,
                vec![crate::providers::AddModelInput {
                    id: "gpt-5".into(),
                    display_name: "GPT-5".into(),
                    ..Default::default()
                }],
            )
            .unwrap();
        (dir, providers, format!("custom:{pid}/gpt-5"))
    }

    struct OfficialUpstream {
        url: String,
        hits: Arc<std::sync::atomic::AtomicUsize>,
        task: tokio::task::JoinHandle<()>,
    }

    impl Drop for OfficialUpstream {
        fn drop(&mut self) {
            self.task.abort();
        }
    }

    async fn official_upstream(body: Vec<u8>) -> OfficialUpstream {
        use std::sync::atomic::{AtomicUsize, Ordering};

        use axum::Router;

        let hits = Arc::new(AtomicUsize::new(0));
        let counted = Arc::clone(&hits);
        let payload = Arc::new(body);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let task = tokio::spawn(async move {
            let app = Router::new().fallback(move || {
                let counted = Arc::clone(&counted);
                let payload = Arc::clone(&payload);
                async move {
                    counted.fetch_add(1, Ordering::SeqCst);
                    crate::backend::proto_bytes_response((*payload).clone())
                }
            });
            let _ = axum::serve(listener, app).await;
        });
        OfficialUpstream {
            url: format!("http://{addr}"),
            hits,
            task,
        }
    }

    fn official_available_body() -> Vec<u8> {
        AvailableModelsAddition {
            model_names: vec!["claude-4.5-opus".into()],
            models: vec![AvailableModel {
                name: "claude-4.5-opus".into(),
                default_on: true,
                ..Default::default()
            }],
            ..Default::default()
        }
        .encode_to_vec()
    }

    fn official_usable_body() -> Vec<u8> {
        UsableModelsAddition {
            models: vec![agent::ModelDetails {
                model_id: "claude-4.5-opus".into(),
                display_name: "Claude 4.5 Opus".into(),
                ..Default::default()
            }],
        }
        .encode_to_vec()
    }

    #[derive(Clone, Copy)]
    enum CatalogRpc {
        Available,
        Usable,
    }

    async fn post_catalog_rpc(
        providers: ProviderStore,
        settings: Arc<CatalogSettings>,
        proxy: CursorProxy,
        path: &str,
        rpc: CatalogRpc,
    ) -> Vec<u8> {
        use axum::{Router, body::to_bytes, routing::post};
        use tower::ServiceExt;

        let app = match rpc {
            CatalogRpc::Available => Router::new().route(path, post(available_models)),
            CatalogRpc::Usable => Router::new().route(path, post(usable_models)),
        }
        .layer(Extension(providers))
        .layer(Extension(proxy))
        .layer(Extension(settings));
        let response = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(path)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap()
            .to_vec()
    }

    #[tokio::test]
    async fn available_models_merges_official_models_by_default() {
        use std::sync::atomic::Ordering;

        let (dir, providers, local_id) = store_with_custom_chat_model();
        let settings = Arc::new(CatalogSettings::at(dir.path().join("catalog.json")));
        let upstream = official_upstream(official_available_body()).await;
        let bytes = post_catalog_rpc(
            providers,
            settings,
            CursorProxy::at(&upstream.url),
            "/catalog",
            CatalogRpc::Available,
        )
        .await;
        let decoded = AvailableModelsAddition::decode(bytes.as_slice()).unwrap();
        assert!(
            decoded.model_names.contains(&"claude-4.5-opus".into()),
            "{decoded:?}"
        );
        assert!(decoded.model_names.contains(&local_id), "{decoded:?}");
        assert!(!decoded.use_model_parameters);
        assert!(decoded.display_configuration.is_none());
        assert!(upstream.hits.load(Ordering::SeqCst) >= 1);
    }

    #[tokio::test]
    async fn available_models_omits_official_models_when_hidden() {
        use std::sync::atomic::Ordering;

        let (dir, providers, local_id) = store_with_custom_chat_model();
        let settings = Arc::new(CatalogSettings::at(dir.path().join("catalog.json")));
        settings
            .set_official_models(OfficialModels::Hidden)
            .unwrap();
        let upstream = official_upstream(official_available_body()).await;
        let bytes = post_catalog_rpc(
            providers,
            settings,
            CursorProxy::at(&upstream.url),
            "/catalog",
            CatalogRpc::Available,
        )
        .await;
        let decoded = AvailableModelsAddition::decode(bytes.as_slice()).unwrap();
        assert_eq!(decoded.model_names, vec![local_id.clone()]);
        assert_eq!(decoded.models.len(), 1);
        assert_eq!(decoded.models[0].name, local_id);
        assert!(decoded.use_model_parameters);
        assert_eq!(
            decoded
                .display_configuration
                .and_then(|config| config.routed_model_view_config)
                .and_then(|config| config.hide_routed_model_view),
            Some(true)
        );
        assert_eq!(upstream.hits.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn usable_models_omits_official_models_when_hidden() {
        use std::sync::atomic::Ordering;

        let (dir, providers, local_id) = store_with_custom_chat_model();
        let settings = Arc::new(CatalogSettings::at(dir.path().join("catalog.json")));
        settings
            .set_official_models(OfficialModels::Hidden)
            .unwrap();
        let upstream = official_upstream(official_usable_body()).await;
        let bytes = post_catalog_rpc(
            providers,
            settings,
            CursorProxy::at(&upstream.url),
            "/usable",
            CatalogRpc::Usable,
        )
        .await;
        let decoded = UsableModelsAddition::decode(bytes.as_slice()).unwrap();
        assert_eq!(decoded.models.len(), 1);
        assert_eq!(decoded.models[0].model_id, local_id);
        assert_eq!(upstream.hits.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn default_variant_falls_back_when_high_effort_is_excluded() {
        let mut model = descriptor();
        model.efforts = Some(vec!["low".into(), "medium".into()]);
        let available =
            available_plugin_model(&model, ContextPreset::K200, SmartModeClassifier::Off);
        let defaults: Vec<&ModelVariant> = available
            .variants
            .iter()
            .filter(|variant| variant.is_default_non_max_config == Some(true))
            .collect();
        assert_eq!(defaults.len(), 1);
        assert!(
            defaults[0]
                .parameter_values
                .iter()
                .any(|value| value.id == "reasoning" && value.value == "low")
        );
    }

    #[test]
    fn available_models_json_uses_proto3_camel_case_and_merges_upstream() {
        let model = descriptor();
        let addition = available_models_addition(
            &[model],
            ContextPreset::K200,
            SmartModeClassifier::Off,
            OfficialModels::Shown,
        );
        let upstream = serde_json::json!({
            "modelNames": ["official-model"],
            "models": [{ "name": "official-model", "defaultOn": true }]
        });
        let merged_bytes =
            merge_json_catalog(&serde_json::to_vec(&upstream).unwrap(), &addition).unwrap();
        let merged: serde_json::Value = serde_json::from_slice(&merged_bytes).unwrap();
        let names = merged["modelNames"].as_array().unwrap();
        assert_eq!(names[0], "official-model");
        assert!(names.len() > 1);
        let models = merged["models"].as_array().unwrap();
        assert_eq!(models.len(), 2);
        assert!(models[1].get("clientDisplayName").is_some());
        assert!(models[1].get("parameterDefinitions").is_some());
    }
}
