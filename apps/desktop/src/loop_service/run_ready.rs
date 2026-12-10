//! The `RunReady` wire builders: prompt-model metadata, the advertised
//! `feature_flags` map, and the background-summarization thresholds.
//!
//! These are pure functions over the model identity and the context window.
//! They sit next to `handshake` (the mode tables) because they are all
//! "server → client handshake" shape; the stream/invocation machinery lives in
//! `inference`. Field semantics: `docs/protocol/cursor-prompt-model-metadata.md`,
//! `docs/protocol/cursor-feature-flags.md`, and `docs/protocol/aiserver-v1.md`.

use std::collections::HashMap;

use super::handshake::{AskQuestionGuidance, AskQuestionSettings, SubagentMode};
use crate::model::CatalogModel;
use crate::protocol::proto::inference::v1 as pb;
use crate::saturating;

/// Client `DYNAMIC_TOOL_PROFILES` value that offloads MCP / generated tools
/// into `<dynamic_tools>` + `CallDynamicTool`. See
/// `docs/protocol/cursor-feature-flags.md` §3.3.
const DYNAMIC_TOOL_PROFILE: &str = "final";
/// Client `MANAGED_LOCAL_FEATURE_FLAGS.outputNotificationLimit`. Caps
/// background-job completion notifications; a number, not a bool.
const OUTPUT_NOTIFICATION_LIMIT: f64 = 1000.0;
/// Advertised on both `RunReady` and `InferenceResponseInfo` so the client's
/// handshake capability and per-invocation response agree.
pub(super) const SUPPORTS_SELF_SUMMARY: bool = true;
const SUMMARY_UNUSED_WINDOW_PERCENT: f64 = 0.1;
/// Absolute unused-token floor that runs alongside the percentage thresholds,
/// so small-window models start/persist summarization at the same "unused"
/// budget instead of waiting for 90%. Matches upstream (`docs/up_sample.json`).
const SUMMARY_UNUSED_TOKENS: u64 = 10_000;
const DEFAULT_SUMMARY_PROMPT_CHARS: u64 = 2_800_000;
const SUMMARY_PROMPT_SCALE_WINDOW: u64 = 1_000_000;

/// Bool keys advertised as `true`. The map is the client's 0/1 gate for
/// prompt/tool shape: empty ⇒ no `promptConfig` and the verbose all-static
/// layout; non-empty ⇒ the client **replaces** (does not merge) its pinned
/// fallback `MANAGED_LOCAL_FEATURE_FLAGS` / `121.js` `J`. Every key that
/// fallback used to supply therefore has to be sent explicitly, plus the
/// shape-neutral bits that are not in `J` and a handful of extra
/// client-local-safe flags that upstream also sends as `true`.
///
/// See `docs/protocol/cursor-feature-flags.md`. `userMessageTimestamps` and
/// `useMinimalHarness` stay off: they rewrite the prompt prefix / tool set.
const TRUE_FEATURE_FLAGS: &[&str] = &[
    // Not in `J`; they trim the prompt, keep `promptConfig` alive, and pair
    // with the A1 summarization thresholds / A2 line-number bits.
    "compactShellDescription",
    "enableReadToolNegativeOffset",
    "localAgentMarkdownImages",
    "promptContextUsageTree",
    "summarizationGrowthGuard",
    // `MANAGED_LOCAL_FEATURE_FLAGS` bools that are `true` (`enableReadToolNegativeOffset`
    // is already listed above). `disableBackgroundTaskFollowUp` is `false`
    // and `outputNotificationLimit` is a number, so they are inserted
    // separately in [`prompt_feature_flags`].
    "closeStdin",
    "enableBackgroundTaskProgress",
    "enableDebugSubagent",
    "enableEmptyResponseRetry",
    "enableExploreSubagent",
    "enableSandboxSharedBuildCache",
    "longRunningJobs",
    "nalLoopDetection",
    "subagentSupportInterrupt",
    "useClientSideSubagent",
    // Extra client-local-safe flags (upstream `true`): Ask-mode readonly
    // Shell, WebFetch credential stripping, hook `additionalContext`, and
    // re-rendering `<user_info>` after summarization / context recovery.
    "enableHookAdditionalContext",
    "enableReadonlyShell",
    "rerenderUserInfoOnRequestContextRecovery",
    "rerenderUserInfoOnSummarization",
    "stripCredentialedUrls",
];

/// The advertised `feature_flags` map. Non-empty on purpose: that is what
/// turns `promptConfig` on (and therefore `enable_line_numbers` / `loop_nudge`).
/// Because the client does `metadata.featureFlags ?? MANAGED_LOCAL_FEATURE_FLAGS`
/// with no merge, this map has to include the fallback baseline or those
/// tools and retries silently disappear.
pub(super) fn prompt_feature_flags(
    ask_question: &AskQuestionSettings,
    subagent_mode: SubagentMode,
) -> HashMap<String, pb::RunInferenceFlagValue> {
    let mut flags = HashMap::with_capacity(TRUE_FEATURE_FLAGS.len() + 10);
    for key in TRUE_FEATURE_FLAGS {
        flags.insert((*key).into(), flag_true());
    }
    // Explicit `false` restores the fallback: omitting the key after a
    // non-empty map is sent would leave it `undefined` and disable job
    // completion notifications / the notify-first Await description.
    flags.insert("disableBackgroundTaskFollowUp".into(), flag_false());
    match subagent_mode {
        SubagentMode::Sync => {
            // Explicit `false` switches `Await` to shell-only (`AwaitShell`),
            // since `daemon.cjs` treats `undefined !== false` as enabled.
            flags.insert("enableAwaitForSubagents".into(), flag_false());
            flags.insert("enableBoundedSubagentAwait".into(), flag_false());
        }
        SubagentMode::Async => {
            flags.insert("defaultSubagentsRunInBackground".into(), flag_true());
            flags.insert("enableAwaitForSubagents".into(), flag_true());
            flags.insert("enableBoundedSubagentAwait".into(), flag_true());
        }
    }
    flags.insert(
        "outputNotificationLimit".into(),
        number_flag(OUTPUT_NOTIFICATION_LIMIT),
    );
    flags.insert(
        "dynamicToolProfile".into(),
        string_flag(DYNAMIC_TOOL_PROFILE),
    );
    if !ask_question.enabled_modes.is_empty() {
        if ask_question.anti_tool_description {
            flags.insert("enableAntiAskQuestionToolDescription".into(), flag_true());
        }
        match ask_question.guidance {
            AskQuestionGuidance::Off => {}
            AskQuestionGuidance::DecisionsOnly => {
                flags.insert("askQuestionDecisionGuidance".into(), flag_true());
            }
            AskQuestionGuidance::Full => {
                flags.insert("askQuestionSystemPromptGuidance".into(), flag_true());
            }
        }
        if ask_question.anti_user_rule {
            flags.insert("enableAntiAskQuestionUserRule".into(), flag_true());
        }
        if ask_question.anti_system_reminder {
            flags.insert("enableAntiAskQuestionSysReminder".into(), flag_true());
        }
    }
    flags
}

fn flag_true() -> pb::RunInferenceFlagValue {
    pb::RunInferenceFlagValue {
        value: Some(pb::run_inference_flag_value::Value::BoolValue(true)),
    }
}

fn flag_false() -> pb::RunInferenceFlagValue {
    pb::RunInferenceFlagValue {
        value: Some(pb::run_inference_flag_value::Value::BoolValue(false)),
    }
}

fn number_flag(value: f64) -> pb::RunInferenceFlagValue {
    pb::RunInferenceFlagValue {
        value: Some(pb::run_inference_flag_value::Value::NumberValue(value)),
    }
}

fn string_flag(value: &str) -> pb::RunInferenceFlagValue {
    pb::RunInferenceFlagValue {
        value: Some(pb::run_inference_flag_value::Value::StringValue(
            value.into(),
        )),
    }
}

pub(super) fn summarization_config(
    resolved_model: Option<&pb::InferenceRequestedModel>,
    context_window_tokens: Option<u64>,
) -> pb::RunInferenceSummarizationConfig {
    pb::RunInferenceSummarizationConfig {
        model: resolved_model.cloned(),
        is_fallback_to_main_model: true,
        max_prompt_chars: summary_prompt_chars(context_window_tokens),
        background: Some(pb::RunInferenceBackgroundSummarizationConfig {
            unused_tokens_threshold_to_start: saturating::option_i32_from_u64(
                SUMMARY_UNUSED_TOKENS,
            ),
            unused_percent_tokens_threshold_to_start: Some(SUMMARY_UNUSED_WINDOW_PERCENT),
            unused_tokens_threshold_to_persist: saturating::option_i32_from_u64(
                SUMMARY_UNUSED_TOKENS,
            ),
            unused_percent_tokens_threshold_to_persist: Some(SUMMARY_UNUSED_WINDOW_PERCENT),
            // Re-check the start threshold before swapping context mid-loop,
            // and keep the pre-summarization context if summarization errors
            // (upstream is silent; `false` would surface a placeholder error).
            require_trigger_threshold_for_mid_loop_persist: true,
            discard_on_error: true,
        }),
    }
}

fn summary_prompt_chars(context_window_tokens: Option<u64>) -> i32 {
    let window =
        context_window_tokens.filter(|window| *window > 0 && *window < SUMMARY_PROMPT_SCALE_WINDOW);
    let chars = window.map_or(DEFAULT_SUMMARY_PROMPT_CHARS, |window| {
        DEFAULT_SUMMARY_PROMPT_CHARS.saturating_mul(window) / SUMMARY_PROMPT_SCALE_WINDOW
    });
    saturating::i32_from_u64(chars)
}

const SUBAGENT_FORCE_POLICY_NONE: &str = "none";

/// The `RunReady` subagent model config: the models a Task can resolve to,
/// plus the client's per-subagent overrides folded to wire strings. See
/// `docs/protocol/cursor-subagent-model-config.md`.
pub(super) fn subagent_model_config(
    parent_model: &str,
    models: &[CatalogModel],
    request: &pb::RunInferenceRunRequest,
) -> pb::RunInferenceSubagentModelConfig {
    use pb::run_inference_subagent_model_override::Selection;
    let mut seen = std::collections::HashSet::new();
    let slugs = models
        .iter()
        .map(|m| m.id.as_str())
        .chain(
            request
                .selected_subagent_models
                .iter()
                .map(|m| m.model_id.as_str()),
        )
        .filter(|slug| !slug.is_empty() && *slug != "default" && seen.insert(*slug));
    let overrides = request
        .subagent_model_overrides
        .iter()
        .filter_map(|entry| {
            let (kind, model_id) = match entry.selection.as_ref()? {
                Selection::Model(m) if m.model_id == "default" => ("inherit", None),
                Selection::Model(m) if !m.model_id.is_empty() => {
                    ("model", Some(m.model_id.clone()))
                }
                Selection::Inherit(true) => ("inherit", None),
                Selection::Disabled(true) => ("disabled", None),
                _ => return None,
            };
            Some(pb::RunInferenceResolvedSubagentModelOverride {
                subagent_type: entry.subagent_type.clone(),
                kind: kind.into(),
                model_id,
            })
        })
        .collect();
    pb::RunInferenceSubagentModelConfig {
        force_policy: SUBAGENT_FORCE_POLICY_NONE.into(),
        force_model_id: None,
        parent_max_mode: false,
        models: slugs
            .map(|slug| pb::RunInferenceSubagentModelPolicy {
                slug: slug.into(),
                advertised: true,
                valid: true,
                blocked: false,
                requires_max_mode: false,
                representative_cost_dollars: 0.0,
                legacy_aliases: Vec::new(),
                turned_off_by_user: false,
            })
            .collect(),
        overrides,
        task_tool_omitted: false,
        parent_requested_model_name: parent_model.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SERVED_MODEL_ID: &str = "plugin:dev.cursorbyoknext.plugins.magpie/magpie/missing/model";

    #[test]
    fn summarization_uses_the_resolved_model_identity() {
        let resolved = pb::InferenceRequestedModel {
            model_id: SERVED_MODEL_ID.into(),
            ..Default::default()
        };
        let config = summarization_config(Some(&resolved), Some(356_000));
        assert_eq!(
            config.model.map(|model| model.model_id),
            Some(SERVED_MODEL_ID.into())
        );
    }

    /// The background thresholds must carry the absolute unused-token floor and
    /// the persist/error flags, not just the two percentages: without them a
    /// small-window model waits until 90% used before compressing, and a failed
    /// summary replaces the live context with a placeholder. Values match
    /// upstream (`docs/up_sample.json`, A1).
    #[test]
    fn summarization_background_matches_the_upstream_thresholds() {
        let config = summarization_config(None, Some(356_000));
        let background = config.background.expect("background thresholds are set");
        assert_eq!(background.unused_tokens_threshold_to_start, Some(10_000));
        assert_eq!(
            background.unused_percent_tokens_threshold_to_start,
            Some(SUMMARY_UNUSED_WINDOW_PERCENT)
        );
        assert_eq!(background.unused_tokens_threshold_to_persist, Some(10_000));
        assert_eq!(
            background.unused_percent_tokens_threshold_to_persist,
            Some(SUMMARY_UNUSED_WINDOW_PERCENT)
        );
        assert!(background.require_trigger_threshold_for_mid_loop_persist);
        assert!(background.discard_on_error);
    }

    /// The advertised `feature_flags` map is what turns `promptConfig` on for
    /// the client (an empty map makes it skip `promptConfig` and render the
    /// verbose prompt). Pin the exact set: the managed-local fallback
    /// baseline, the extra client-local-safe flags, and the tool-layout
    /// profile. Omitting a fallback key after the map is non-empty would
    /// silently drop Await / Task / empty-response retry.
    #[test]
    fn prompt_feature_flags_are_the_advertised_set() {
        let flags = prompt_feature_flags(&AskQuestionSettings::default(), SubagentMode::Sync);
        let mut keys: Vec<&str> = flags.keys().map(String::as_str).collect();
        keys.sort_unstable();
        assert_eq!(
            keys,
            [
                "askQuestionDecisionGuidance",
                "closeStdin",
                "compactShellDescription",
                "disableBackgroundTaskFollowUp",
                "dynamicToolProfile",
                "enableAntiAskQuestionToolDescription",
                "enableAwaitForSubagents",
                "enableBackgroundTaskProgress",
                "enableBoundedSubagentAwait",
                "enableDebugSubagent",
                "enableEmptyResponseRetry",
                "enableExploreSubagent",
                "enableHookAdditionalContext",
                "enableReadToolNegativeOffset",
                "enableReadonlyShell",
                "enableSandboxSharedBuildCache",
                "localAgentMarkdownImages",
                "longRunningJobs",
                "nalLoopDetection",
                "outputNotificationLimit",
                "promptContextUsageTree",
                "rerenderUserInfoOnRequestContextRecovery",
                "rerenderUserInfoOnSummarization",
                "stripCredentialedUrls",
                "subagentSupportInterrupt",
                "summarizationGrowthGuard",
                "useClientSideSubagent",
            ]
        );
        for key in TRUE_FEATURE_FLAGS {
            assert_eq!(
                flags[*key].value,
                Some(pb::run_inference_flag_value::Value::BoolValue(true)),
                "{key} must be an explicit true"
            );
        }
        assert_eq!(
            flags["askQuestionDecisionGuidance"].value,
            Some(pb::run_inference_flag_value::Value::BoolValue(true)),
        );
        assert_eq!(
            flags["enableAntiAskQuestionToolDescription"].value,
            Some(pb::run_inference_flag_value::Value::BoolValue(true)),
        );
        assert_eq!(
            flags["disableBackgroundTaskFollowUp"].value,
            Some(pb::run_inference_flag_value::Value::BoolValue(false)),
        );
        assert_eq!(
            flags["enableAwaitForSubagents"].value,
            Some(pb::run_inference_flag_value::Value::BoolValue(false)),
        );
        assert_eq!(
            flags["enableBoundedSubagentAwait"].value,
            Some(pb::run_inference_flag_value::Value::BoolValue(false)),
        );
        assert_eq!(
            flags["outputNotificationLimit"].value,
            Some(pb::run_inference_flag_value::Value::NumberValue(
                OUTPUT_NOTIFICATION_LIMIT
            )),
        );
        assert_eq!(
            flags["dynamicToolProfile"].value,
            Some(pb::run_inference_flag_value::Value::StringValue(
                DYNAMIC_TOOL_PROFILE.into()
            )),
        );
        for key in [
            "defaultSubagentsRunInBackground",
            "userMessageTimestamps",
            "useMinimalHarness",
            "enableComposer2CustomUserRules",
            "enableBrowserSubagent",
            "enableShellSubagent",
            "askQuestionSystemPromptGuidance",
            "enableAntiAskQuestionUserRule",
            "enableAntiAskQuestionSysReminder",
        ] {
            assert!(!flags.contains_key(key), "{key} stays off by default");
        }
    }

    #[test]
    fn async_subagent_mode_enables_background_default_and_subagent_await() {
        let flags = prompt_feature_flags(&AskQuestionSettings::default(), SubagentMode::Async);
        assert_eq!(
            flags["defaultSubagentsRunInBackground"].value,
            Some(pb::run_inference_flag_value::Value::BoolValue(true)),
        );
        assert_eq!(
            flags["enableAwaitForSubagents"].value,
            Some(pb::run_inference_flag_value::Value::BoolValue(true)),
        );
        assert_eq!(
            flags["enableBoundedSubagentAwait"].value,
            Some(pb::run_inference_flag_value::Value::BoolValue(true)),
        );
        assert_eq!(
            flags["disableBackgroundTaskFollowUp"].value,
            Some(pb::run_inference_flag_value::Value::BoolValue(false)),
        );
    }

    #[test]
    fn ask_question_feature_flags_follow_settings_and_disabled_modes() {
        let full = prompt_feature_flags(
            &AskQuestionSettings {
                anti_tool_description: false,
                guidance: AskQuestionGuidance::Full,
                anti_user_rule: true,
                anti_system_reminder: true,
                ..AskQuestionSettings::default()
            },
            SubagentMode::Sync,
        );
        assert!(!full.contains_key("enableAntiAskQuestionToolDescription"));
        assert!(!full.contains_key("askQuestionDecisionGuidance"));
        assert_eq!(
            full["askQuestionSystemPromptGuidance"].value,
            Some(pb::run_inference_flag_value::Value::BoolValue(true)),
        );
        assert_eq!(
            full["enableAntiAskQuestionUserRule"].value,
            Some(pb::run_inference_flag_value::Value::BoolValue(true)),
        );
        assert_eq!(
            full["enableAntiAskQuestionSysReminder"].value,
            Some(pb::run_inference_flag_value::Value::BoolValue(true)),
        );

        let all_modes_off = prompt_feature_flags(
            &AskQuestionSettings {
                enabled_modes: Vec::new(),
                anti_tool_description: true,
                guidance: AskQuestionGuidance::Full,
                anti_user_rule: true,
                anti_system_reminder: true,
                auto_reject_first: true,
            },
            SubagentMode::Sync,
        );
        for key in [
            "askQuestionDecisionGuidance",
            "askQuestionSystemPromptGuidance",
            "enableAntiAskQuestionToolDescription",
            "enableAntiAskQuestionUserRule",
            "enableAntiAskQuestionSysReminder",
        ] {
            assert!(
                !all_modes_off.contains_key(key),
                "{key} must stay omitted when no mode enables AskQuestion"
            );
        }
    }
}
