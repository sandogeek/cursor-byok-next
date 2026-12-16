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
    let model = available_plugin_model(&descriptor(), ContextPreset::M1, SmartModeClassifier::Off);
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
    let available = available_plugin_model(&model, ContextPreset::K200, SmartModeClassifier::Off);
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
    let available = available_plugin_model(&model, ContextPreset::K200, SmartModeClassifier::Off);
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
    let available = available_plugin_model(&model, ContextPreset::K200, SmartModeClassifier::Off);
    assert_eq!(parameter_values(&available, "context"), ["100000"]);
    assert_eq!(parameter_labels(&available, "context"), ["100K (Custom)"]);
}

#[test]
fn a_window_that_is_a_preset_is_not_offered_twice() {
    let mut model = descriptor();
    model.context_window = Some(800_000);
    let available = available_plugin_model(&model, ContextPreset::K800, SmartModeClassifier::Off);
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
    let off = available_plugin_model(&descriptor(), ContextPreset::K200, SmartModeClassifier::Off);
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
    let available = available_plugin_model(&model, ContextPreset::K200, SmartModeClassifier::Off);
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
