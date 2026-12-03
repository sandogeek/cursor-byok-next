//! Folds a plugin model into the model-identity labels Cursor's client accepts.
//!
//! Everything here is derived from stable model configuration (display name,
//! plugin model id, provider type), never from a request, so the values stay
//! identical across turns and the client's prompt prefix keeps its cache.

/// The plugin model a run is pinned to, as the run itself needs it.
#[derive(Debug)]
pub(super) struct LocalModel {
    pub display_name: String,
    /// The id the plugin gave the model, which often carries the family
    /// (`gemini-3-pro`, `glm-5.3`, `claude-sonnet-4.5`).
    pub model_id: String,
    /// The provider declaration's `providerType`, which plugins mostly set to
    /// their own brand (`magpie` / `plugin`).
    pub provider_type: String,
}

/// One vendor family and the words that identify it, split by how far each
/// source can be trusted.
struct Family {
    vendor: &'static str,
    /// Whole words accepted from `providerType`. That field is a product
    /// identity (`magpie`, `plugin`, `z.ai`), so it only counts when it *is* a
    /// vendor name, matched as one token or after removing separators.
    providers: &'static [&'static str],
    /// Substrings accepted from the model id and the display name, where a
    /// family legitimately appears inside a longer name (`claude-sonnet-4.5`,
    /// `Gemini 3 Pro`).
    names: &'static [&'static str],
}

/// Ordered most-specific first: a Claude name must win over a gateway whose
/// `providerType` happens to mention another vendor.
const FAMILIES: [Family; 4] = [
    Family {
        vendor: "anthropic",
        providers: &["anthropic", "claude"],
        names: &["anthropic", "claude", "sonnet", "opus", "haiku"],
    },
    Family {
        vendor: "google",
        providers: &["google", "gemini"],
        names: &["google", "gemini", "gemma"],
    },
    Family {
        vendor: "xai",
        providers: &["xai", "grok"],
        names: &["grok"],
    },
    Family {
        vendor: "zai",
        providers: &["zai", "zhipu", "glm"],
        names: &["zhipu", "glm"],
    },
];

fn provider_declares(provider_type: &str, candidates: &[&str]) -> bool {
    let words: Vec<&str> = provider_type
        .split(['-', '_', '.', '/'])
        .filter(|word| !word.is_empty())
        .collect();
    // `z.ai` and `zai` name the same vendor; only a separator differs.
    let squashed = words.concat();
    candidates
        .iter()
        .any(|word| words.contains(word) || squashed == *word)
}

/// The `vendor` label the client's allowlist accepts for this model.
///
/// The model family decides it, not the provider declaration: a plugin's
/// `providerType` is its own brand (`magpie` / `plugin`), so it only counts
/// when it literally names a vendor. Everything the allowlist does not
/// recognise — `DeepSeek`, `Qwen`, `Kimi`, `Mistral`, a numeric id — folds to
/// `openai` rather than `unknown`: both pass the allowlist, but `unknown`
/// selects a tool set for no family in particular, while `openai` names the
/// generic `StrReplace` + `Write` shape those models are served with.
///
/// Wire-protocol words are deliberately not family words: `messages`, `chat`
/// and `responses` say how a model is called, not who trained it. Many
/// gateways serve non-Claude models over an Anthropic-compatible
/// `POST /v1/messages`, so matching `messages` would relabel them `anthropic`
/// and hand them Anthropic's tool shape (MCP tuple schemas, computer-use gate,
/// semantic-search parameters).
pub(super) fn prompt_vendor(model: Option<&LocalModel>) -> &'static str {
    let Some(model) = model else {
        return "openai";
    };
    let provider_type = model.provider_type.to_ascii_lowercase();
    let model_id = model.model_id.to_ascii_lowercase();
    let display_name = model.display_name.to_ascii_lowercase();
    FAMILIES
        .iter()
        .find(|family| {
            let declared = provider_declares(&provider_type, family.providers);
            let named = family
                .names
                .iter()
                .any(|word| model_id.contains(word) || display_name.contains(word));
            declared || named
        })
        .map_or("openai", |family| family.vendor)
}

fn has_openai_name(text: &str) -> bool {
    text.to_ascii_lowercase()
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|token| !token.is_empty())
        .any(|token| {
            token == "openai"
                || token == "codex"
                || token == "chatgpt"
                || token.starts_with("gpt")
                || matches!(token, "o1" | "o3" | "o4")
        })
}

/// The `self_summary_flavor` label the client's allowlist accepts for this
/// model (`KNOWN_SELF_SUMMARY_FLAVORS`: `generic`, `anthropic-explicit`,
/// `openai-compact`, `xai-compact`).
///
/// All four compaction handlers run entirely inside Cursor's client (including
/// `xai-compact`'s local `compaction/segment_NNN.md` persistence). Models that
/// only fell back to `vendor = "openai"` for tool-set selection (`DeepSeek`,
/// `Qwen`, `Kimi`, `Matterhorn`, unknown) stay on `generic` alongside Google
/// and Z.ai rather than taking `OpenAI`'s handoff framing.
pub(super) fn self_summary_flavor(model: Option<&LocalModel>) -> &'static str {
    let Some(model) = model else {
        return "generic";
    };
    match prompt_vendor(Some(model)) {
        "anthropic" => "anthropic-explicit",
        "xai" => "xai-compact",
        "openai"
            if provider_declares(&model.provider_type.to_ascii_lowercase(), &["openai"])
                || has_openai_name(&model.model_id)
                || has_openai_name(&model.display_name) =>
        {
            "openai-compact"
        }
        _ => "generic",
    }
}

/// The `prompt_version` label the client accepts, chosen from the model family.
///
/// The client allowlist is `dsv3-1018`, `dsv3-1205`, `cursor-0226`, `latest`,
/// `gpt5-codex`, `codex-cloud`, `haiku`; any other value fails the whole run
/// with `unrecognized-model-family`. Only two of them are reachable from a
/// plugin model:
///
/// - `haiku` for Claude Haiku, because that is the family whose read tool
///   schema is `{path, line_range}`; telling the client `latest` would make it
///   advertise `{target_file, offset, limit}` instead.
/// - `cursor-0226` for Cursor's Composer / Matterhorn slug family and the Grok
///   product prompts, which the client itself maps to that version.
/// - everything else stays `latest`, the neutral family that keeps this loop's
///   own prompt and the generic `StrReplace` + `Write` tool shape.
///
/// The Composer family bits (`is_composer_matterhorn`, `use_dsv3_harness`) stay
/// off: with `vendor` not `cursor` the client keeps its unified local agent
/// config and this loop's prompt. See
/// `docs/protocol/cursor-prompt-model-metadata.md` §9.
pub(super) fn prompt_version(model: Option<&LocalModel>) -> &'static str {
    let Some(model) = model else {
        return "latest";
    };
    let model_id = model.model_id.to_ascii_lowercase();
    let display_name = model.display_name.to_ascii_lowercase();
    // Model ids use hyphens (`grok-4.6`), display names often spaces
    // (`Grok 4.6`); fold both to one separator before matching a family.
    let normalize = |text: &str| text.replace(['-', '_'], " ");
    let model_id = normalize(&model_id);
    let display_name = normalize(&display_name);
    let mentions = |family: &str| {
        let family = normalize(family);
        model_id.contains(&family) || display_name.contains(&family)
    };
    if mentions("haiku") {
        return "haiku";
    }
    if [
        "composer",
        "matterhorn",
        "vega",
        "grok 4.5",
        "grok 4.6",
        "grok 4.7",
    ]
    .iter()
    .any(|family| mentions(family))
    {
        return "cursor-0226";
    }
    "latest"
}

/// The model-identity labels and family bits the client reads next to each
/// other in `RunInferencePromptModelMetadata`.
///
/// The family bits decide read-tool schema wording and tool-set shape; they are
/// derived from the same folded `vendor` as the labels, so a Claude model on an
/// OpenAI-branded gateway still gets Anthropic's shape. The Composer bits are
/// deliberately not here: they switch the client to Cursor's DSV3 harness (see
/// §9), which would replace this loop's prompt and tool names.
pub(super) struct Identity {
    pub vendor: &'static str,
    pub prompt_version: &'static str,
    pub claude: bool,
    pub sonnet: bool,
    pub gpt5: bool,
}

/// Derives every model-identity label from stable model configuration.
pub(super) fn identity(model: Option<&LocalModel>) -> Identity {
    let vendor = prompt_vendor(model);
    let (name, id) = model.map_or((String::new(), String::new()), |model| {
        (
            model.display_name.to_ascii_lowercase(),
            model.model_id.to_ascii_lowercase(),
        )
    });
    let mentions = |family: &str| name.contains(family) || id.contains(family);
    let claude = vendor == "anthropic"
        && ["claude", "sonnet", "opus", "haiku"]
            .iter()
            .any(|family| mentions(family));
    let gpt5 = vendor != "anthropic" && (name.starts_with("gpt-5") || id.starts_with("gpt-5"));
    Identity {
        vendor,
        prompt_version: prompt_version(model),
        claude,
        sonnet: claude && mentions("sonnet"),
        gpt5,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn model(provider_type: &str, model_id: &str, display_name: &str) -> LocalModel {
        LocalModel {
            display_name: display_name.into(),
            model_id: model_id.into(),
            provider_type: provider_type.into(),
        }
    }

    /// The client fails the whole run when `vendor` is not one it knows, so
    /// every plugin model must fold into an allowlisted label. The family is
    /// read from the provider type, the plugin's model id and the display name;
    /// anything unrecognised lands on `openai`, never `unknown`.
    #[test]
    fn recognises_model_families_from_any_of_the_three_names() {
        let cases = [
            // providerType names the vendor directly
            (
                "anthropic",
                "claude-opus-5-5",
                "Claude Opus 5.5",
                "anthropic",
            ),
            ("ANTHROPIC", "claude-opus-5-5", "Opus", "anthropic"),
            ("openai", "gpt-6-astra", "GPT-6 Astra", "openai"),
            ("google", "gemini-3-pro", "Gemini 3 Pro", "google"),
            ("xai", "grok-4.6", "Grok 4.6", "xai"),
            ("zai", "glm-5.3", "GLM-5.3", "zai"),
            ("Z.AI", "some-model", "Some Model", "zai"),
            // A provider type is only read as a whole token: a brand that
            // merely contains a family word does not name that vendor.
            ("notanthropic", "some-model", "Some Model", "openai"),
            // Protocol names are not vendor names: a gateway can forward a
            // non-Claude model over an Anthropic-compatible `/v1/messages`.
            ("messages", "some-model", "Some Model", "openai"),
            (
                "anthropic",
                "minimax-m2",
                "MiniMax M2 (Anthropic API)",
                "anthropic",
            ),
            ("magpie", "deepseek-v4.1-flash", "messages", "openai"),
            // family only in the plugin model id
            ("magpie", "gemini-3-pro", "Gemini 3 Pro", "google"),
            ("magpie", "grok-4.6-fast", "Grok 4.6", "xai"),
            ("magpie", "glm-5.3", "GLM-5.3", "zai"),
            ("magpie", "claude-sonnet-5.5", "Sonnet 5.5", "anthropic"),
            // family only in the display name
            ("plugin", "some-model", "Claude Sonnet 5.5", "anthropic"),
            ("magpie", "some-model", "Gemini 3 Pro", "google"),
            ("magpie", "some-model", "Grok 4.7", "xai"),
            ("magpie", "some-model", "Zhipu GLM-5.3", "zai"),
            // brand-only provider types and families with no branch fold to openai
            ("magpie", "deepseek-v4.1-flash", "DeepSeek V4.1", "openai"),
            ("plugin", "kimi-k3.1-pro", "Kimi K3.1 Pro", "openai"),
            ("plugin", "qwen-4-max", "Qwen 4 Max", "openai"),
            ("magpie", "matterhorn", "Matterhorn", "openai"),
            ("", "", "", "openai"),
        ];
        for (provider_type, model_id, display_name, expected) in cases {
            let local = model(provider_type, model_id, display_name);
            assert_eq!(
                prompt_vendor(Some(&local)),
                expected,
                "{provider_type} / {model_id} / {display_name}"
            );
        }
    }

    #[test]
    fn a_run_with_no_configured_model_uses_openai() {
        assert_eq!(prompt_vendor(None), "openai");
        assert_eq!(prompt_version(None), "latest");
        assert_eq!(self_summary_flavor(None), "generic");
    }

    #[test]
    fn self_summary_flavors_follow_the_client_compaction_handlers() {
        let cases = [
            // Anthropic / Claude -> anthropic-explicit (even when served via an openai-labeled gateway)
            (
                "anthropic",
                "claude-opus-4-6",
                "Claude Opus 4.6",
                "anthropic-explicit",
            ),
            (
                "magpie",
                "claude-sonnet-4.5",
                "Sonnet 4.5",
                "anthropic-explicit",
            ),
            (
                "openai",
                "claude-haiku-4.5",
                "Claude Haiku 4.5",
                "anthropic-explicit",
            ),
            // xAI / Grok -> xai-compact
            ("xai", "grok-4.5", "Grok 4.5", "xai-compact"),
            ("magpie", "grok-4.6-fast", "Grok 4.6", "xai-compact"),
            // Explicit OpenAI / GPT / o-series / Codex -> openai-compact
            ("openai", "some-model", "Some Model", "openai-compact"),
            ("magpie", "gpt-5.4", "GPT-5.4", "openai-compact"),
            ("magpie", "gpt-4o", "GPT 4o", "openai-compact"),
            ("magpie", "gpt-5-codex", "GPT-5 Codex", "openai-compact"),
            ("magpie", "o3-pro", "o3 Pro", "openai-compact"),
            ("magpie", "o4-mini-high", "o4 Mini", "openai-compact"),
            ("magpie", "o1", "OpenAI o1", "openai-compact"),
            // Non-OpenAI models that fall back to vendor=openai, plus Google / Z.ai -> generic
            ("magpie", "deepseek-v4.1-flash", "DeepSeek V4.1", "generic"),
            ("plugin", "kimi-k3.1-pro", "Kimi K3.1 Pro", "generic"),
            ("plugin", "qwen-4-max", "Qwen 4 Max", "generic"),
            ("magpie", "gemini-3-pro", "Gemini 3 Pro", "generic"),
            ("magpie", "glm-5.3", "GLM-5.3", "generic"),
            ("magpie", "matterhorn", "Matterhorn", "generic"),
            // Wire protocol words and partial brand names do not trigger vendor flavors
            ("messages", "some-model", "Some Model", "generic"),
            ("responses", "some-model", "Some Model", "generic"),
            ("notopenai", "some-model", "Some Model", "generic"),
            ("", "", "", "generic"),
        ];
        for (provider_type, model_id, display_name, expected) in cases {
            let local = model(provider_type, model_id, display_name);
            assert_eq!(
                self_summary_flavor(Some(&local)),
                expected,
                "{provider_type} / {model_id} / {display_name}"
            );
        }
    }

    /// Only the two prompt families the client maps itself are derived:
    /// Haiku's read schema is its own, and Cursor's Composer/Grok slugs are
    /// `cursor-0226`. Everything else keeps this loop's neutral `latest`.
    #[test]
    fn prompt_versions_follow_the_family_the_client_maps() {
        let cases = [
            // Haiku has its own `{path, line_range}` read schema.
            ("claude-haiku-4.5", "Claude Haiku 4.5", "haiku"),
            ("anthropic", "Haiku 5.5", "haiku"),
            ("magpie", "claude-haiku-4.5", "haiku"),
            // Cursor's Composer / Matterhorn slugs and the Grok product prompts.
            ("composer-2.5", "Composer 2.5 Fast", "cursor-0226"),
            ("composer-2-6", "Composer 2.6", "cursor-0226"),
            ("vega", "Vega", "cursor-0226"),
            ("vega-fast", "Vega Fast", "cursor-0226"),
            ("matterhorn", "Matterhorn", "cursor-0226"),
            ("grok-4.5", "Grok 4.5", "cursor-0226"),
            ("grok-4.6-fast", "Grok 4.6", "cursor-0226"),
            ("grok-4.7", "Grok 4.7", "cursor-0226"),
            // No client-mapped family: this loop keeps its own prompt.
            ("claude-sonnet-4.5", "Claude Sonnet 4.5", "latest"),
            ("claude-opus-5-5", "Claude Opus 5.5", "latest"),
            ("gpt-5-codex", "GPT-5 Codex", "latest"),
            ("gemini-3-pro", "Gemini 3 Pro", "latest"),
            ("glm-5.3", "GLM-5.3", "latest"),
            ("deepseek-v4.1-flash", "DeepSeek V4.1 Flash", "latest"),
            ("qwen-4-max", "Qwen 4 Max", "latest"),
            ("", "", "latest"),
        ];
        for (model_id, display_name, expected) in cases {
            let local = model("magpie", model_id, display_name);
            assert_eq!(
                prompt_version(Some(&local)),
                expected,
                "{model_id} / {display_name}"
            );
        }
    }
}
