use super::*;

fn temp_store() -> (tempfile::TempDir, Store) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path().join("providers.json")).unwrap();
    (dir, store)
}

#[test]
fn builtin_local_magpie_defaults_off_and_keeps_its_saved_switch() {
    let (dir, store) = temp_store();
    let store = store.with_local_magpie();
    let snapshot = store.snapshot();
    assert_eq!(snapshot.providers.len(), 1);
    assert_eq!(snapshot.providers[0].id, LOCAL_MAGPIE_PROVIDER_ID);
    assert!(!snapshot.providers[0].enabled);

    store
        .set_provider_enabled(LOCAL_MAGPIE_PROVIDER_ID, Toggle::Enabled)
        .unwrap();
    let reopened = Store::open(dir.path().join("providers.json"))
        .unwrap()
        .with_local_magpie();
    let snapshot = reopened.snapshot();
    assert_eq!(snapshot.providers.len(), 1);
    assert!(snapshot.providers[0].enabled);
}

#[test]
fn gemini_protocol_round_trips_through_provider_storage() {
    let (dir, store) = temp_store();
    let (id, _) = store
        .create_provider(
            "google",
            "https://generativelanguage.googleapis.com/v1beta",
            ProtocolKind::Gemini,
            Some("main"),
            Some("test-key"),
        )
        .unwrap();
    store
        .add_models(
            &id,
            vec![AddModelInput {
                id: "gemini-3-pro".into(),
                ..AddModelInput::default()
            }],
        )
        .unwrap();
    let full_id = custom_model_id(&id, "gemini-3-pro");
    let reopened = Store::open(dir.path().join("providers.json")).unwrap();
    let target = reopened.resolve_call(&full_id).unwrap();
    assert_eq!(target.protocol, ProtocolKind::Gemini);
    assert_eq!(target.upstream_model_id, "gemini-3-pro");
}

#[test]
fn masks_secrets_and_redacts_debug() {
    assert_eq!(mask_secret("sk-1234567890abcd"), "sk-1…abcd");
    assert_eq!(mask_secret("short"), "••••");
    assert_eq!(mask_secret("12345678"), "••••");
    let record = ProviderKeyRecord {
        id: "k1".into(),
        label: "main".into(),
        secret: "sk-super-secret-value".into(),
        enabled: true,
    };
    let formatted = format!("{record:?}");
    assert!(!formatted.contains("sk-super-secret-value"));
    assert!(formatted.contains("[REDACTED]"));
}

#[test]
fn normalizes_and_validates_base_urls() {
    assert_eq!(
        normalize_base_url(" https://api.openai.com/v1/ ").unwrap(),
        "https://api.openai.com/v1"
    );
    assert_eq!(host_label("https://aihub.dog/v1"), "aihub.dog");
    assert_eq!(host_label("http://127.0.0.1:3425"), "127.0.0.1:3425");
    assert!(normalize_base_url("ftp://example.com").is_err());
    assert!(normalize_base_url("https://user:pass@example.com").is_err());
    assert!(normalize_base_url("not-a-url").is_err());
}

#[test]
fn persists_round_trips_and_rotates_enabled_keys() {
    let (dir, store) = temp_store();
    let (id, snap) = store
        .create_provider(
            "aihub-openai",
            "https://aihub.dog/v1/",
            ProtocolKind::OpenAiChat,
            Some("主密钥"),
            Some("sk-first-key-1111"),
        )
        .unwrap();
    assert_eq!(snap.providers.len(), 1);
    assert_eq!(snap.providers[0].base_url, "https://aihub.dog/v1");
    assert_eq!(snap.providers[0].keys[0].masked_secret, "sk-f…1111");

    let snap = store
        .add_key(&id, "备用密钥", "sk-second-key-2222")
        .unwrap();
    let first_key_id = snap.providers[0].keys[0].id.clone();

    store
        .add_models(
            &id,
            vec![AddModelInput {
                id: "gpt-5".into(),
                display_name: "GPT-5".into(),
                protocol: Some(ProtocolKind::OpenAiResponses),
                images: true,
                max_output_tokens: Some(16_384),
                ..AddModelInput::default()
            }],
        )
        .unwrap();

    let full_id = custom_model_id(&id, "gpt-5");
    let first = store.resolve_call(&full_id).unwrap();
    let second = store.resolve_call(&full_id).unwrap();
    let third = store.resolve_call(&full_id).unwrap();
    assert_eq!(first.secret, "sk-first-key-1111");
    assert_eq!(second.secret, "sk-second-key-2222");
    assert_eq!(third.secret, "sk-first-key-1111");
    assert_eq!(first.protocol, ProtocolKind::OpenAiResponses);

    store
        .set_key_enabled(&id, &first_key_id, Toggle::Disabled)
        .unwrap();
    let fourth = store.resolve_call(&full_id).unwrap();
    assert_eq!(fourth.secret, "sk-second-key-2222");

    // Re-open from disk and check mode + catalog filtering.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(dir.path().join("providers.json"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600);
    }
    let reopened = Store::open(dir.path().join("providers.json")).unwrap();
    let catalog = reopened.configured_models();
    assert_eq!(catalog.len(), 1);
    assert_eq!(catalog[0].id, full_id);
    assert_eq!(catalog[0].display_name, "GPT-5");
}

#[test]
fn hides_models_when_provider_disabled_or_without_enabled_keys() {
    let (_dir, store) = temp_store();
    let (id, _) = store
        .create_provider(
            "no-key",
            "https://example.com",
            ProtocolKind::Anthropic,
            None,
            None,
        )
        .unwrap();
    store
        .add_models(
            &id,
            vec![AddModelInput {
                id: "claude-sonnet-4-5".into(),
                display_name: "Sonnet 4.5".into(),
                protocol: None,
                images: true,
                max_output_tokens: None,
                ..AddModelInput::default()
            }],
        )
        .unwrap();
    assert!(
        store.configured_models().is_empty(),
        "a provider with no enabled models configures none"
    );
    assert!(
        store
            .resolve_call(&custom_model_id(&id, "claude-sonnet-4-5"))
            .is_err()
    );

    let snap = store.add_key(&id, "k1", "sk-ant-1234567890").unwrap();
    assert_eq!(store.configured_models().len(), 1);
    assert_eq!(snap.providers[0].keys.len(), 1);

    store.set_provider_enabled(&id, Toggle::Disabled).unwrap();
    assert!(
        store.configured_models().is_empty(),
        "a disabled provider configures no models"
    );
}

fn update(model_id: &str) -> ModelUpdate {
    ModelUpdate {
        model_id: model_id.into(),
        display_name: model_id.into(),
        protocol: None,
        images: false,
        max_output_tokens: None,
        context_window: None,
        price: None,
        efforts: None,
        fast: true,
        call_id_policy: CallIdPolicy::default(),
        system_prompt: None,
        headers: Vec::new(),
    }
}

#[test]
fn persists_extended_model_fields_into_catalog_and_calls() {
    let (dir, store) = temp_store();
    let (id, _) = store
        .create_provider(
            "extended",
            "https://example.com/v1",
            ProtocolKind::OpenAiChat,
            None,
            None,
        )
        .unwrap();
    store.add_key(&id, "k1", "sk-1234567890").unwrap();
    store
        .add_models(
            &id,
            vec![AddModelInput {
                id: "gpt-5".into(),
                display_name: "GPT-5".into(),
                images: true,
                max_output_tokens: Some(8192),
                context_window: Some(1_000_000),
                price: Some(ModelPrice {
                    input: 2.5,
                    output: 10.0,
                    cache_read: 0.5,
                    cache_write: 3.0,
                    cache_write_1h: Some(4.0),
                    tiers: vec![ModelPriceTier {
                        above: 400_000,
                        input: 5.0,
                        output: 20.0,
                        cache_read: 1.0,
                        cache_write: 6.0,
                    }],
                }),
                efforts: Some(vec!["high".into(), "low".into(), "high".into()]),
                fast: false,
                call_id_policy: CallIdPolicy::Truncate64,
                system_prompt: Some("  Be terse.  ".into()),
                headers: vec![ModelHeader {
                    name: "X-Trace".into(),
                    value: "on".into(),
                }],
                ..AddModelInput::default()
            }],
        )
        .unwrap();

    let snapshot = store.snapshot();
    let model = &snapshot.providers[0].models[0];
    assert_eq!(model.context_window, Some(1_000_000));
    assert_eq!(model.efforts, Some(vec!["low".into(), "high".into()]));
    assert!(!model.fast);
    assert_eq!(model.call_id_policy, CallIdPolicy::Truncate64);
    assert_eq!(model.system_prompt.as_deref(), Some("Be terse."));
    assert_eq!(
        model.headers,
        vec![ModelHeader {
            name: "x-trace".into(),
            value: "on".into(),
        }]
    );
    assert_eq!(model.price.as_ref().unwrap().cache_write_1h, Some(4.0));

    let full_id = custom_model_id(&id, "gpt-5");
    let catalog = store.configured_models();
    assert_eq!(catalog[0].context_window, Some(1_000_000));
    assert_eq!(catalog[0].efforts, Some(vec!["low".into(), "high".into()]));
    assert!(!catalog[0].fast);

    let target = store.resolve_call(&full_id).unwrap();
    assert_eq!(target.call_id_policy, CallIdPolicy::Truncate64);
    assert_eq!(target.context_window, Some(1_000_000));
    assert_eq!(target.system_prompt.as_deref(), Some("Be terse."));
    assert_eq!(target.headers[0].name, "x-trace");

    // The price survives a restart for the call log's estimate.
    let reopened = Store::open(dir.path().join("providers.json")).unwrap();
    let price = reopened.price(&full_id).unwrap();
    assert!((price.output - 10.0).abs() < 1e-9);
    assert_eq!(price.tiers[0].above, 400_000);
    assert!((price.cost_usd(500_000, 1_000, 0, 0) - 2.52).abs() < 1e-9);
}

#[test]
fn update_models_writes_every_draft_or_none() {
    let (dir, store) = temp_store();
    let (id, _) = store
        .create_provider(
            "atomic",
            "https://example.com/v1",
            ProtocolKind::OpenAiChat,
            None,
            None,
        )
        .unwrap();
    store.add_key(&id, "k1", "sk-1234567890").unwrap();
    store
        .add_models(
            &id,
            vec![
                AddModelInput {
                    id: "a".into(),
                    display_name: "A".into(),
                    ..AddModelInput::default()
                },
                AddModelInput {
                    id: "b".into(),
                    display_name: "B".into(),
                    ..AddModelInput::default()
                },
            ],
        )
        .unwrap();

    let mut renamed = update("a");
    renamed.display_name = "A renamed".into();
    let mut broken = update("b");
    broken.headers = vec![ModelHeader {
        name: "bad header".into(),
        value: "on".into(),
    }];
    assert!(
        store
            .update_models(&id, vec![renamed.clone(), broken])
            .is_err()
    );
    assert_eq!(store.snapshot().providers[0].models[0].display_name, "A");

    assert!(
        store
            .update_models(&id, vec![update("a"), update("a")])
            .is_err()
    );

    let mut staged = update("b");
    staged.images = true;
    staged.call_id_policy = CallIdPolicy::Truncate64;
    staged.context_window = Some(200_000);
    store.update_models(&id, vec![renamed, staged]).unwrap();
    let reopened = Store::open(dir.path().join("providers.json")).unwrap();
    let models = &reopened.snapshot().providers[0].models;
    assert_eq!(models[0].display_name, "A renamed");
    assert_eq!(models[0].call_id_policy, CallIdPolicy::Preserve);
    assert!(models[1].images);
    assert_eq!(models[1].call_id_policy, CallIdPolicy::Truncate64);
    assert_eq!(models[1].context_window, Some(200_000));
    assert_eq!(
        reopened
            .resolve_call(&custom_model_id(&id, "a"))
            .unwrap()
            .call_id_policy,
        CallIdPolicy::Preserve
    );
    assert_eq!(
        reopened
            .resolve_call(&custom_model_id(&id, "b"))
            .unwrap()
            .call_id_policy,
        CallIdPolicy::Truncate64
    );
}

#[test]
fn model_test_target_ignores_disabled_flags_but_needs_a_key() {
    let (_dir, store) = temp_store();
    let (id, _) = store
        .create_provider(
            "tested",
            "https://example.com/v1",
            ProtocolKind::OpenAiChat,
            None,
            None,
        )
        .unwrap();
    store
        .add_models(
            &id,
            vec![AddModelInput {
                id: "m".into(),
                protocol: Some(ProtocolKind::Anthropic),
                ..AddModelInput::default()
            }],
        )
        .unwrap();
    assert!(store.resolve_test(&id, "m").is_err());

    store.add_key(&id, "k1", "sk-1234567890").unwrap();
    store.set_provider_enabled(&id, Toggle::Disabled).unwrap();
    store.set_model_enabled(&id, "m", Toggle::Disabled).unwrap();
    let target = store.resolve_test(&id, "m").unwrap();
    assert_eq!(target.protocol, ProtocolKind::Anthropic);
    assert_eq!(target.upstream_model_id, "m");
}

#[test]
fn set_models_enabled_writes_the_whole_group_or_none() {
    let (dir, store) = temp_store();
    let (id, _) = store
        .create_provider(
            "grouped",
            "https://example.com/v1",
            ProtocolKind::OpenAiChat,
            None,
            None,
        )
        .unwrap();
    store.add_key(&id, "k1", "sk-1234567890").unwrap();
    store
        .add_models(
            &id,
            vec![
                AddModelInput {
                    id: "g1/a".into(),
                    ..AddModelInput::default()
                },
                AddModelInput {
                    id: "g1/b".into(),
                    ..AddModelInput::default()
                },
            ],
        )
        .unwrap();
    let ids = vec!["g1/a".to_owned(), "g1/b".to_owned()];

    store
        .set_models_enabled(&id, &ids, Toggle::Disabled)
        .unwrap();
    assert!(
        store.snapshot().providers[0]
            .models
            .iter()
            .all(|m| !m.enabled)
    );
    let reopened = Store::open(dir.path().join("providers.json")).unwrap();
    assert!(
        reopened.snapshot().providers[0]
            .models
            .iter()
            .all(|m| !m.enabled)
    );

    store
        .set_models_enabled(&id, &ids, Toggle::Enabled)
        .unwrap();
    assert!(
        store.snapshot().providers[0]
            .models
            .iter()
            .all(|m| m.enabled)
    );

    // One unknown id leaves every model as it was.
    let mixed = vec!["g1/a".to_owned(), "missing".to_owned()];
    assert!(
        store
            .set_models_enabled(&id, &mixed, Toggle::Disabled)
            .is_err()
    );
    assert!(
        store.snapshot().providers[0]
            .models
            .iter()
            .all(|m| m.enabled)
    );
}

#[test]
fn system_one_models_are_excluded_from_chat_catalog_but_available_for_auto_review() {
    let (_dir, store) = temp_store();
    let (chat_pid, _) = store
        .create_provider(
            "openrouter",
            "https://openrouter.ai/api/v1",
            ProtocolKind::OpenAiChat,
            Some("k1"),
            Some("sk-1234567890"),
        )
        .unwrap();
    store
        .add_models(
            &chat_pid,
            vec![
                AddModelInput {
                    id: "openai/gpt-5".into(),
                    display_name: "GPT-5".into(),
                    ..AddModelInput::default()
                },
                AddModelInput {
                    id: "perplexity/pplx-decider-flash-v1.3:free".into(),
                    display_name: "Decider Flash".into(),
                    protocol: Some(ProtocolKind::SystemOne),
                    ..AddModelInput::default()
                },
            ],
        )
        .unwrap();

    let (sys_pid, _) = store
        .create_provider(
            "typesafe",
            "https://api.typesafe.ai/v1",
            ProtocolKind::SystemOne,
            Some("k1"),
            Some("sk-1234567890"),
        )
        .unwrap();
    store
        .add_models(
            &sys_pid,
            vec![AddModelInput {
                id: "jev-1.14".into(),
                display_name: "Jev 1.14".into(),
                ..AddModelInput::default()
            }],
        )
        .unwrap();

    let chat_model_id = custom_model_id(&chat_pid, "openai/gpt-5");
    let override_sys_id = custom_model_id(&chat_pid, "perplexity/pplx-decider-flash-v1.3:free");
    let provider_sys_id = custom_model_id(&sys_pid, "jev-1.14");

    let catalog = store.configured_models();
    assert_eq!(catalog.len(), 1);
    assert_eq!(catalog[0].id, chat_model_id);
    assert!(store.model(&chat_model_id).is_some());
    assert!(store.model(&override_sys_id).is_none());
    assert!(store.model(&provider_sys_id).is_none());

    assert_eq!(
        store.auto_review_model(&override_sys_id).map(|(_, p)| p),
        Some(ProtocolKind::SystemOne)
    );
    assert_eq!(
        store.auto_review_model(&provider_sys_id).map(|(_, p)| p),
        Some(ProtocolKind::SystemOne)
    );
    assert_eq!(
        store.resolve_call(&override_sys_id).unwrap().protocol,
        ProtocolKind::SystemOne
    );
    assert_eq!(
        store.resolve_call(&provider_sys_id).unwrap().protocol,
        ProtocolKind::SystemOne
    );
}
