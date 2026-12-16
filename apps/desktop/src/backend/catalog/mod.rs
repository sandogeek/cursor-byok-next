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

    pub(crate) fn snapshot_for_rollback(&self) -> Result<CatalogRollbackSnapshot> {
        let state = self.state.read().clone();
        let disk_bytes = match fs::read(&self.path) {
            Ok(data) => Some(data),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => return Err(error.into()),
        };
        Ok(CatalogRollbackSnapshot { state, disk_bytes })
    }

    pub(crate) fn restore_rollback(&self, snapshot: CatalogRollbackSnapshot) -> Result<()> {
        match snapshot.disk_bytes.as_deref() {
            Some(data) => {
                if let Some(parent) = self.path.parent()
                    && !parent.as_os_str().is_empty()
                {
                    fs::create_dir_all(parent)?;
                }
                crate::storage::write(&self.path, data)?;
            }
            None => match fs::remove_file(&self.path) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(error.into()),
            },
        }
        let auto_review = snapshot.state.auto_review_model.clone();
        let ask_question = snapshot.state.ask_question.clone();
        let subagent_mode = snapshot.state.subagent_mode;
        *self.state.write() = snapshot.state;
        let _ = self.auto_review_tx.send(auto_review);
        let _ = self.ask_question_tx.send(ask_question);
        let _ = self.subagent_mode_tx.send(subagent_mode);
        Ok(())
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

/// Raw pre-import catalog state used to roll back a partially failed backup import.
pub(crate) struct CatalogRollbackSnapshot {
    state: CatalogState,
    disk_bytes: Option<Vec<u8>>,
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
mod tests;
