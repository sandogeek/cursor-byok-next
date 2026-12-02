//! The `RunReady` handshake tables the client reads verbatim.

use crate::protocol::proto::inference::v1 as pb;

/// The mode rows the official managed-local `RunReady` advertises, captured
/// from Cursor 3.32.10 (`docs/up_sample.json`).
///
/// Only `agent` and `plan` carry a switch tool, and both may only switch
/// between those two; every other mode answers in place. No row enables the
/// `AskQuestion` tool, so the client reaches for it only through
/// `ask_question_config` and plan mode asks inline instead.
pub(super) fn agent_mode_configs() -> Vec<pb::RunInferenceAgentModeConfig> {
    const MODES: [&str; 6] = ["agent", "chat", "plan", "debug", "triage", "multitask"];
    const SWITCH: [&str; 2] = ["plan", "agent"];
    MODES
        .into_iter()
        .map(|mode| pb::RunInferenceAgentModeConfig {
            mode_id: mode.into(),
            enable_ask_question_tool: false,
            switch_mode_tool_config: matches!(mode, "agent" | "plan").then(|| {
                pb::RunInferenceSwitchModeToolConfig {
                    target_modes: SWITCH.into_iter().map(str::to_owned).collect(),
                }
            }),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The client builds each turn's tool set and prompt from these rows, so
    /// the shape has to match the official managed-local handshake: six rows,
    /// a plan/agent switch on `agent` and `plan` only, and no per-mode
    /// `AskQuestion` tool.
    #[test]
    fn agent_mode_configs_match_the_official_handshake() {
        let configs = agent_mode_configs();
        let modes: Vec<&str> = configs
            .iter()
            .map(|config| config.mode_id.as_str())
            .collect();
        assert_eq!(
            modes,
            ["agent", "chat", "plan", "debug", "triage", "multitask"]
        );
        assert!(
            configs
                .iter()
                .all(|config| !config.enable_ask_question_tool)
        );
        for config in &configs {
            let targets = config.switch_mode_tool_config.as_ref().map(|switch| {
                switch
                    .target_modes
                    .iter()
                    .map(String::as_str)
                    .collect::<Vec<_>>()
            });
            let expected =
                matches!(config.mode_id.as_str(), "agent" | "plan").then(|| vec!["plan", "agent"]);
            assert_eq!(targets, expected, "mode {}", config.mode_id);
        }
    }
}
