use super::*;

/// Family bits follow the folded vendor rather than the model's name: a
/// Claude model on an OpenAI-branded gateway is still Anthropic's tool
/// shape, and no folded vendor may claim the Composer family.
#[test]
fn prompt_model_metadata_family_bits_follow_the_folded_vendor() {
    let cases = [
        ("magpie", "claude-sonnet-4.5", "Sonnet 4.5", true, false),
        ("openai", "claude-opus-5-5", "Opus 5.5", true, false),
        ("magpie", "gpt-5-codex", "GPT-5 Codex", false, true),
        ("google", "gemini-3-pro", "Gemini 3 Pro", false, false),
        ("xai", "grok-4.6", "Grok 4.6", false, false),
    ];
    for (provider_type, model_id, display_name, claude, gpt5) in cases {
        let local = LocalModel {
            display_name: display_name.into(),
            model_id: model_id.into(),
            provider_type: provider_type.into(),
        };
        let metadata = run_setup(Some(&local), &[])
            .prompt_model_metadata(&pb::RunInferenceRunRequest::default(), None);
        assert_eq!(metadata.is_claude_4x, claude, "{display_name}");
        assert_eq!(metadata.is_sonnet4, claude && model_id.contains("sonnet"));
        assert_eq!(metadata.is_gpt5, gpt5, "{display_name}");
        assert_eq!(metadata.is_gpt5_family, gpt5, "{display_name}");
    }
}

/// The client fails the whole run when `vendor` is not one it knows, so
/// every plugin model must fold into an allowlisted label. The family is
/// read from the provider type, the plugin's model id and the display name;
/// anything unrecognised lands on `openai`, never `unknown`. The fold
/// itself is `model_vendor::tests`; this locks the wire value and the
/// prompt version it travels with.
#[test]
fn prompt_model_metadata_sends_allowlisted_vendors_and_prompt_versions() {
    let cases = [
        ("Anthropic", "Claude Opus 5.5", "latest"),
        ("Claude Sonnet", "Claude Sonnet 5.5", "latest"),
        ("claude-haiku-4.5", "Claude Haiku 4.5", "haiku"),
        ("Composer 2.5 Fast", "composer-2.5", "cursor-0226"),
        ("Vega", "vega-fast", "cursor-0226"),
        ("openai", "GPT-6 Astra", "latest"),
        ("google", "Gemini 3 Pro", "latest"),
        ("xai", "Grok 4.6", "cursor-0226"),
        ("zai", "GLM-5.3", "latest"),
        ("magpie", "DeepSeek V4.1", "latest"),
    ];
    for (model_id, display_name, prompt_version) in cases {
        let local = LocalModel {
            display_name: display_name.into(),
            model_id: model_id.into(),
            provider_type: "plugin".into(),
        };
        let metadata = run_setup(Some(&local), &[])
            .prompt_model_metadata(&pb::RunInferenceRunRequest::default(), None);
        assert!(
            ["anthropic", "openai", "google", "xai", "zai"].contains(&metadata.vendor.as_str()),
            "{display_name}: {} is outside the client allowlist",
            metadata.vendor
        );
        assert_eq!(metadata.prompt_version, prompt_version, "{display_name}");
        // A prompt version alone must not switch the client to Cursor's
        // DSV3 harness; see `docs/protocol/cursor-prompt-model-metadata.md` §9.
        assert!(!metadata.use_dsv3_harness, "{display_name}");
        assert!(!metadata.is_composer_matterhorn, "{display_name}");
    }
}

/// The client takes its unified config while `use_dsv3_harness` is off, and
/// that config only reads `self_identity_name` for the "powered by …" line.
/// `persona` must still be an allowlisted value in case the DSV3 branch is
/// ever enabled, and both stay constant across models so the system prefix
/// never moves. See `docs/protocol/cursor-prompt-model-metadata.md` §12.
#[test]
fn prompt_model_metadata_keeps_the_identity_fields_constant() {
    let models = [
        ("magpie", "deepseek-v4.1-flash", "DeepSeek V4.1 Flash"),
        ("anthropic", "claude-opus-5-5", "Claude Opus 5.5"),
        ("xai", "grok-4.6-fast", "Grok 4.6"),
        ("magpie", "matterhorn", "Matterhorn"),
        ("", "", ""),
    ];
    for (provider_type, model_id, display_name) in models {
        let local = LocalModel {
            display_name: display_name.into(),
            model_id: model_id.into(),
            provider_type: provider_type.into(),
        };
        let metadata = run_setup(Some(&local), &[])
            .prompt_model_metadata(&pb::RunInferenceRunRequest::default(), None);
        assert_eq!(metadata.persona, "auto", "{display_name}");
        assert_eq!(metadata.self_identity_name, "Cursor", "{display_name}");
    }
}

#[test]
fn invocation_cancellation_propagates_from_the_run() {
    let run = CancellationToken::new();
    let invocation = run.child_token();
    assert!(!invocation.is_cancelled());
    run.cancel();
    assert!(invocation.is_cancelled());
}

#[tokio::test(start_paused = true)]
async fn the_last_subscription_cancels_a_disconnected_run_after_its_grace_period() {
    let root = tempfile::tempdir().unwrap();
    let service = InferenceService::new(
        PluginHost::for_test(root.path()).unwrap(),
        KnowledgeService::with_root(root.path().join("rules")).unwrap(),
        CallStore::at(root.path().join("calls.db")),
    );
    let (sender, _receiver) = mpsc::channel(1);
    let run = Arc::new(Run {
        input: sender,
        output: Arc::new(OutputHub::new()),
        next_seqno: AsyncMutex::new(0),
        subscriptions: Mutex::default(),
        cancellation: CancellationToken::new(),
    });
    service
        .state
        .lock()
        .insert("run".into(), InferenceRoute::Local(Arc::clone(&run)));
    let (_receiver, subscription) = service.subscribe("run".into(), Arc::clone(&run));
    drop(subscription);
    tokio::task::yield_now().await;
    assert!(!run.cancellation.is_cancelled());
    let (_receiver, subscription) = service.subscribe("run".into(), Arc::clone(&run));
    tokio::time::advance(DISCONNECTED_RUN_GRACE).await;
    tokio::task::yield_now().await;
    assert!(
        !run.cancellation.is_cancelled(),
        "reconnecting must keep the run alive"
    );
    drop(subscription);
    tokio::task::yield_now().await;
    assert!(!run.cancellation.is_cancelled());
    tokio::time::advance(DISCONNECTED_RUN_GRACE).await;
    tokio::task::yield_now().await;
    assert!(run.cancellation.is_cancelled());
    assert!(run.output.is_closed());
    assert!(service.route("run").is_none());
}

#[tokio::test(start_paused = true)]
async fn wait_route_times_out_when_no_bidi_append_arrives() {
    let root = tempfile::tempdir().unwrap();
    let service = InferenceService::new(
        PluginHost::for_test(root.path()).unwrap(),
        KnowledgeService::with_root(root.path().join("rules")).unwrap(),
        CallStore::at(root.path().join("calls.db")),
    );
    let mut waiting = std::pin::pin!(service.wait_route("missing"));
    tokio::select! {
        biased;
        result = &mut waiting => panic!("wait_route resolved too early: {result:?}"),
        () = tokio::task::yield_now() => {}
    }
    tokio::time::advance(RUN_HANDSHAKE_TIMEOUT).await;
    let error = waiting.await.expect_err("must time out");
    assert!(matches!(error, Error::Timeout(_)), "{error}");
}

#[tokio::test(start_paused = true)]
async fn a_local_run_without_a_subscriber_expires_after_the_handshake() {
    let root = tempfile::tempdir().unwrap();
    let service = InferenceService::new(
        PluginHost::for_test(root.path()).unwrap(),
        KnowledgeService::with_root(root.path().join("rules")).unwrap(),
        CallStore::at(root.path().join("calls.db")),
    );
    let route = service
        .begin("orphaned", &plugin_run_message())
        .await
        .unwrap();
    let InferenceRoute::Local(run) = route else {
        panic!("plugin model must start a local run");
    };
    for _ in 0..8 {
        tokio::task::yield_now().await;
    }
    assert!(service.route("orphaned").is_some());
    assert!(!run.cancellation.is_cancelled());
    tokio::time::advance(RUN_HANDSHAKE_TIMEOUT).await;
    for _ in 0..32 {
        if run.cancellation.is_cancelled() && service.route("orphaned").is_none() {
            break;
        }
        tokio::task::yield_now().await;
    }
    assert!(run.cancellation.is_cancelled());
    assert!(run.output.is_closed());
    assert!(service.route("orphaned").is_none());
}

#[tokio::test(start_paused = true)]
async fn subscribing_before_the_handshake_deadline_keeps_the_run() {
    let root = tempfile::tempdir().unwrap();
    let service = InferenceService::new(
        PluginHost::for_test(root.path()).unwrap(),
        KnowledgeService::with_root(root.path().join("rules")).unwrap(),
        CallStore::at(root.path().join("calls.db")),
    );
    let route = service
        .begin("subscribed", &plugin_run_message())
        .await
        .unwrap();
    let InferenceRoute::Local(run) = route else {
        panic!("plugin model must start a local run");
    };
    let (_receiver, subscription) = service.subscribe("subscribed".into(), Arc::clone(&run));
    tokio::time::advance(RUN_HANDSHAKE_TIMEOUT).await;
    tokio::task::yield_now().await;
    assert!(
        !run.cancellation.is_cancelled(),
        "an attached SSE stream must outlive the handshake deadline"
    );
    assert!(service.route("subscribed").is_some());
    drop(subscription);
}

#[tokio::test]
async fn finishing_an_unsubscribed_run_forgets_its_route() {
    let root = tempfile::tempdir().unwrap();
    let service = InferenceService::new(
        PluginHost::for_test(root.path()).unwrap(),
        KnowledgeService::with_root(root.path().join("rules")).unwrap(),
        CallStore::at(root.path().join("calls.db")),
    );
    let route = service
        .begin("finished-unsubscribed", &plugin_run_message())
        .await
        .unwrap();
    let InferenceRoute::Local(run) = route else {
        panic!("plugin model must start a local run");
    };
    run.append(
        0,
        pb::RunInferenceClientMessage {
            message: Some(pb::run_inference_client_message::Message::FinishRun(
                pb::RunInferenceFinishRun {
                    aborted: false,
                    ..Default::default()
                },
            )),
        },
    )
    .await
    .unwrap();
    // The route is dropped by the spawned serve task only after its
    // one-time catalog scan (real async filesystem I/O) finishes. A fixed
    // count of `yield_now` turns spins without waiting for that I/O and
    // raced the scan under CI load, so poll against a real-time deadline
    // instead: it still fails the instant the route never drops.
    let dropped = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        while service.route("finished-unsubscribed").is_some() {
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
    })
    .await;
    assert!(
        dropped.is_ok(),
        "an unsubscribed FinishRun must drop the route within 5s"
    );
    assert!(run.output.is_closed());
}

fn plugin_run_message() -> pb::RunInferenceClientMessage {
    pb::RunInferenceClientMessage {
        message: Some(pb::run_inference_client_message::Message::RunRequest(
            pb::RunInferenceRunRequest {
                conversation_id: "conversation".into(),
                requested_model: Some(pb::InferenceRequestedModel {
                    model_id: "plugin:dev.cursorbyoknext.plugins.magpie/magpie/missing/model"
                        .into(),
                    ..Default::default()
                }),
                ..Default::default()
            },
        )),
    }
}

const SERVED_MODEL_ID: &str = "plugin:dev.cursorbyoknext.plugins.magpie/magpie/missing/model";

fn run_setup<'a>(
    model: Option<&'a LocalModel>,
    models: &'a [PluginModelDescriptor],
) -> RunSetup<'a> {
    RunSetup {
        run_id: "run",
        conversation_id: "conversation",
        model_id: SERVED_MODEL_ID,
        models,
        model,
    }
}

/// `resolved_model` is what the client copies into every later
/// `invoke_model`, tool RPC and attribution label, so it must name the
/// model this run serves. A Task call that named the model by display name
/// still gets the configured plugin id back.
#[test]
fn run_ready_declares_the_served_model_not_the_requested_display_name() {
    let local = LocalModel {
        display_name: "Deepseek V4.1 Flash".into(),
        model_id: "deepseek-v4.1-flash".into(),
        provider_type: "magpie".into(),
    };
    let request = pb::RunInferenceRunRequest {
        requested_model: Some(pb::InferenceRequestedModel {
            model_id: "Deepseek V4.1 Flash".into(),
            max_mode: true,
            parameters: vec![
                pb::InferenceModelParameterValue {
                    id: "context".into(),
                    value: "356k".into(),
                },
                pb::InferenceModelParameterValue {
                    id: "reasoning".into(),
                    value: "high".into(),
                },
            ],
            built_in_model: false,
        }),
        ..Default::default()
    };
    let ready = run_setup(Some(&local), &[]).run_ready_defaults(&request);
    let resolved = ready.resolved_model.expect("RunReady must carry a model");
    assert_eq!(resolved.model_id, SERVED_MODEL_ID);
    // The client derives context window and reasoning effort from these
    // parameters, so resolving the id must not drop or rewrite them.
    assert_eq!(
        resolved.parameters,
        request.requested_model.unwrap().parameters
    );
    assert!(resolved.max_mode);
    assert_eq!(
        ready.routed_model_display_name.as_deref(),
        Some("Deepseek V4.1 Flash")
    );
}

/// A run must never answer `RunReady` without a model: the client treats a
/// missing `resolved_model` as a failed attempt.
#[test]
fn run_ready_always_names_the_served_model() {
    let ready = run_setup(None, &[]).run_ready_defaults(&pb::RunInferenceRunRequest::default());
    assert_eq!(
        ready.resolved_model.map(|model| model.model_id),
        Some(SERVED_MODEL_ID.into())
    );
    assert!(ready.routed_model_display_name.is_none());
}

/// Cursor's `KNOWN_SELF_SUMMARY_FLAVORS` only accepts four values and falls
/// back to `generic` for anything else; pair the model-derived flavor with
/// `self_summary_include_transcript = true` so every flavor carries
/// transcript or segment continuity after compaction.
#[test]
fn run_ready_advertises_allowlisted_self_summary_flavor_and_transcript() {
    let cases = [
        (
            "claude-sonnet-4.5",
            "Claude Sonnet 4.5",
            "anthropic-explicit",
        ),
        ("gpt-5.4", "GPT-5.4", "openai-compact"),
        ("grok-4.6-fast", "Grok 4.6", "xai-compact"),
        ("deepseek-v4.1-flash", "Deepseek V4.1 Flash", "generic"),
        ("gemini-3-pro", "Gemini 3 Pro", "generic"),
    ];
    let request = pb::RunInferenceRunRequest::default();
    for (model_id, display_name, expected) in cases {
        let local = LocalModel {
            display_name: display_name.into(),
            model_id: model_id.into(),
            provider_type: "magpie".into(),
        };
        let ready = run_setup(Some(&local), &[]).run_ready_defaults(&request);
        assert!(ready.supports_self_summary, "{model_id}");
        assert!(ready.self_summary_include_transcript, "{model_id}");
        assert_eq!(
            ready.self_summary_flavor.as_deref(),
            Some(expected),
            "{model_id}"
        );
    }
    let fallback = run_setup(None, &[]).run_ready_defaults(&request);
    assert!(fallback.supports_self_summary);
    assert!(fallback.self_summary_include_transcript);
    assert_eq!(fallback.self_summary_flavor.as_deref(), Some("generic"));
}

/// `request_compression` / `accepts_delta_invocations` / `prompt_cache_refill`
/// stay unadvertised on purpose: this loop's write direction is
/// `BidiAppend` on `127.0.0.1`, so compressed, delta or resumption bodies
/// would only add a decode branch that `start_invocation` rejects, with no
/// observable gain over sending the full request. See
/// `apps/desktop/docs/RUN_READY_PARITY.md` §C. The client never opts in
/// from its side: every one of these is gated on the server's `run_ready`
/// bit.
///
/// `config_fingerprint` (17) and `thinking_notes` (20) are the same kind of
/// deliberate omission: the fingerprint only feeds speculative pre-writes
/// (the client requires a non-empty cached value before it pre-writes, and
/// this loop never accepts an invocation before `run_ready`), and
/// `thinking_notes` only drives the voice-call narration invocations which
/// this loop would forward to a plugin provider without a consumer.
#[test]
fn run_ready_never_advertises_compression_delta_or_refill() {
    let request = pb::RunInferenceRunRequest {
        supports_delta_invocations: true,
        speculative_invocations: true,
        ..Default::default()
    };
    let ready = run_setup(None, &[]).run_ready_defaults(&request);
    assert!(ready.request_compression.is_none());
    assert!(!ready.accepts_delta_invocations);
    assert!(ready.prompt_cache_refill.is_none());
    assert!(ready.config_fingerprint.is_empty());
    assert!(ready.thinking_notes.is_none());
}

/// A plugin model can be named anything, including a Composer slug, so the
/// family bits stay off no matter what the display name looks like. If
/// any of them ever turns true the client switches to Cursor's DSV3
/// prompt, tool names and MCP shape instead of this loop's.
#[test]
fn prompt_model_metadata_never_claims_a_composer_family() {
    let models = [
        "Composer 2.5 Fast",
        "composer-2-6",
        "Vega",
        "Grok 4.6",
        "Matterhorn",
    ];
    for display_name in models {
        let local = LocalModel {
            display_name: display_name.into(),
            model_id: format!("{display_name}-plugin-id"),
            provider_type: "plugin".into(),
        };
        let setup = run_setup(Some(&local), &[]);
        let request = pb::RunInferenceRunRequest::default();
        let metadata = setup.prompt_model_metadata(&request, Some(200_000));
        // `vendor` now follows the family, so assert the allowlist instead
        // of one label; the point here is the Composer bits stay off.
        assert!(
            ["anthropic", "openai", "google", "xai"].contains(&metadata.vendor.as_str()),
            "{display_name}: {} is outside the client allowlist",
            metadata.vendor
        );
        // The slug family does select the `cursor-0226` prompt version, but
        // that alone must not switch the client to Cursor's DSV3 harness.
        assert_eq!(metadata.prompt_version, "cursor-0226", "{display_name}");
        assert!(!metadata.is_composer1, "{display_name}");
        assert!(!metadata.is_composer15, "{display_name}");
        assert!(!metadata.is_composer2, "{display_name}");
        assert!(!metadata.is_composer_matterhorn, "{display_name}");
        assert!(!metadata.is_grok45_product_prompt, "{display_name}");
        assert!(!metadata.is_grok46_product_prompt, "{display_name}");
        assert!(!metadata.is_raw_training_slug, "{display_name}");
        assert!(!metadata.use_dsv3_harness, "{display_name}");
        // Remaining shape-changing flags must never ride along on a
        // Composer-named model: they would rewrite the prompt prefix or
        // swap to a different harness. `dynamicToolProfile` is advertised
        // on purpose (`final`); it is pinned in
        // `prompt_model_metadata_advertises_the_run_ready_flags`.
        for key in [
            "userMessageTimestamps",
            "disableBackgroundTaskFollowUp",
            "useMinimalHarness",
            "enableComposer2CustomUserRules",
        ] {
            assert!(
                !metadata.feature_flags.contains_key(key),
                "{display_name}: {key} decides tool and prompt shape too"
            );
        }
        // The handshake still names the served model, so this stays a
        // metadata-bit decision rather than a downgraded run.
        let ready = setup.run_ready_defaults(&request);
        assert!(ready.resolved_model.is_some(), "{display_name}");
    }
}

/// The advertised `feature_flags` map is what turns `promptConfig` on for
/// the client (an empty map makes it skip `promptConfig` and render the
/// verbose prompt). Pin the exact set: the shape-neutral bools plus
/// `dynamicToolProfile: "final"`. See
/// `docs/protocol/cursor-feature-flags.md` §3.
#[test]
fn prompt_model_metadata_advertises_the_run_ready_flags() {
    let local = LocalModel {
        display_name: "Deepseek V4.1 Flash".into(),
        model_id: "deepseek-v4.1-flash".into(),
        provider_type: "magpie".into(),
    };
    let setup = run_setup(Some(&local), &[]);
    let request = pb::RunInferenceRunRequest::default();
    let metadata = setup.prompt_model_metadata(&request, Some(200_000));

    let mut flags: Vec<&str> = metadata.feature_flags.keys().map(String::as_str).collect();
    flags.sort_unstable();
    assert_eq!(
        flags,
        [
            "compactShellDescription",
            "dynamicToolProfile",
            "enableReadToolNegativeOffset",
            "localAgentMarkdownImages",
            "promptContextUsageTree",
            "summarizationGrowthGuard",
        ]
    );
    for key in [
        "compactShellDescription",
        "enableReadToolNegativeOffset",
        "localAgentMarkdownImages",
        "promptContextUsageTree",
        "summarizationGrowthGuard",
    ] {
        assert_eq!(
            metadata.feature_flags[key].value,
            Some(pb::run_inference_flag_value::Value::BoolValue(true)),
            "{key} must be an explicit true"
        );
    }
    assert_eq!(
        metadata.feature_flags["dynamicToolProfile"].value,
        Some(pb::run_inference_flag_value::Value::StringValue(
            "final".into()
        )),
    );

    // `promptConfig` now exists, so the client reads these instead of its
    // `true / false` fallback. Pin them so a flag-less regression can't
    // silently strip Read line numbers.
    assert!(metadata.enable_line_numbers);
    assert!(metadata.use_sparse_read_line_numbers);
    let loop_nudge = metadata
        .loop_nudge
        .expect("loop_nudge is set with the flag");
    assert_eq!(loop_nudge.min_repetitions, 2);
    assert_eq!(loop_nudge.min_message_length, 10);
    assert!(loop_nudge.inject_reminder);
}

/// End to end over the local stream: the plugin id the run was started
/// with wins over whatever display name the client puts in `RunRequest`.
#[tokio::test]
async fn a_run_ready_frame_names_the_plugin_id_the_run_serves() {
    let root = tempfile::tempdir().unwrap();
    let service = InferenceService::new(
        PluginHost::for_test(root.path()).unwrap(),
        KnowledgeService::with_root(root.path().join("rules")).unwrap(),
        CallStore::at(root.path().join("calls.db")),
    );
    let route = service
        .begin("display-name-run", &plugin_run_message())
        .await
        .unwrap();
    let InferenceRoute::Local(run) = route else {
        panic!("plugin model must start a local run");
    };
    let (mut receiver, subscription) =
        service.subscribe("display-name-run".into(), Arc::clone(&run));
    run.append(
        0,
        pb::RunInferenceClientMessage {
            message: Some(pb::run_inference_client_message::Message::RunRequest(
                pb::RunInferenceRunRequest {
                    conversation_id: "conversation".into(),
                    requested_model: Some(pb::InferenceRequestedModel {
                        model_id: "Deepseek V4.1 Flash".into(),
                        ..Default::default()
                    }),
                    ..Default::default()
                },
            )),
        },
    )
    .await
    .unwrap();
    let frame: pb::RunInferenceServerMessage =
        protocol::decode_unary(&receiver.recv().await.unwrap()).unwrap();
    let Some(pb::run_inference_server_message::Message::RunReady(ready)) = frame.message else {
        panic!("expected RunReady first");
    };
    assert_eq!(
        ready.resolved_model.map(|model| model.model_id),
        Some(SERVED_MODEL_ID.into())
    );
    assert_eq!(ready.self_summary_flavor.as_deref(), Some("generic"));
    assert!(ready.self_summary_include_transcript);
    drop(subscription);
}

#[tokio::test]
async fn official_models_do_not_create_call_records() {
    let root = tempfile::tempdir().unwrap();
    let store = CallStore::at(root.path().join("calls.db"));
    let service = InferenceService::new(
        PluginHost::for_test(root.path()).unwrap(),
        KnowledgeService::with_root(root.path().join("rules")).unwrap(),
        store.clone(),
    );
    let route = service
        .begin(
            "official-run",
            &pb::RunInferenceClientMessage {
                message: Some(pb::run_inference_client_message::Message::RunRequest(
                    pb::RunInferenceRunRequest {
                        conversation_id: "conversation".into(),
                        requested_model: Some(pb::InferenceRequestedModel {
                            model_id: "gpt-5".into(),
                            ..Default::default()
                        }),
                        ..Default::default()
                    },
                )),
            },
        )
        .await
        .unwrap();
    assert!(matches!(route, InferenceRoute::Upstream));
    let snapshot = store.snapshot(200).await;
    assert_eq!(snapshot.calls, Vec::<crate::calls::LlmCallSummary>::new());
    assert_eq!(snapshot.storage.call_count, 0);
}

#[test]
fn output_replays_until_close_then_releases_its_history() {
    let output = OutputHub::new();
    output.emit(Bytes::from_static(b"first"));
    let mut receiver = output.subscribe();
    assert_eq!(receiver.try_recv().unwrap(), Bytes::from_static(b"first"));
    output.close();
    assert!(output.is_closed());
    assert!(!output.has_history());
    assert!(receiver.try_recv().is_err());
    assert!(!output.emit(Bytes::from_static(b"late")));
}

#[tokio::test(start_paused = true)]
async fn idle_run_emits_server_heartbeats_without_polluting_replay_history() {
    let root = tempfile::tempdir().unwrap();
    let service = InferenceService::new(
        PluginHost::for_test(root.path()).unwrap(),
        KnowledgeService::with_root(root.path().join("rules")).unwrap(),
        CallStore::at(root.path().join("calls.db")),
    );
    let route = service
        .begin(
            "heartbeat-run",
            &pb::RunInferenceClientMessage {
                message: Some(pb::run_inference_client_message::Message::RunRequest(
                    pb::RunInferenceRunRequest {
                        conversation_id: "conversation".into(),
                        requested_model: Some(pb::InferenceRequestedModel {
                            model_id:
                                "plugin:dev.cursorbyoknext.plugins.magpie/magpie/missing/model"
                                    .into(),
                            ..Default::default()
                        }),
                        ..Default::default()
                    },
                )),
            },
        )
        .await
        .unwrap();
    let InferenceRoute::Local(run) = route else {
        panic!("plugin model must start a local run");
    };
    let (mut receiver, subscription) = service.subscribe("heartbeat-run".into(), Arc::clone(&run));
    run.append(
        0,
        pb::RunInferenceClientMessage {
            message: Some(pb::run_inference_client_message::Message::RunRequest(
                pb::RunInferenceRunRequest {
                    conversation_id: "conversation".into(),
                    ..Default::default()
                },
            )),
        },
    )
    .await
    .unwrap();
    let first = receiver.recv().await.unwrap();
    let first_msg: pb::RunInferenceServerMessage = protocol::decode_unary(&first).unwrap();
    let Some(pb::run_inference_server_message::Message::RunReady(ready)) = first_msg.message else {
        panic!("expected RunReady first");
    };
    assert!(ready.accepts_client_heartbeat);

    tokio::time::sleep(SERVER_HEARTBEAT_INTERVAL).await;
    let second = receiver.recv().await.unwrap();
    let second_msg: pb::RunInferenceServerMessage = protocol::decode_unary(&second).unwrap();
    assert!(matches!(
        second_msg.message,
        Some(pb::run_inference_server_message::Message::Heartbeat(_))
    ));

    // Heartbeats must stay ephemeral so reconnecting clients only replay real frames.
    let (mut late_receiver, late_subscription) =
        service.subscribe("heartbeat-run".into(), Arc::clone(&run));
    let replayed = late_receiver.try_recv().unwrap();
    let replayed_msg: pb::RunInferenceServerMessage = protocol::decode_unary(&replayed).unwrap();
    assert!(matches!(
        replayed_msg.message,
        Some(pb::run_inference_server_message::Message::RunReady(_))
    ));
    assert!(late_receiver.try_recv().is_err());

    run.append(
        1,
        pb::RunInferenceClientMessage {
            message: Some(pb::run_inference_client_message::Message::FinishRun(
                pb::RunInferenceFinishRun {
                    aborted: false,
                    ..Default::default()
                },
            )),
        },
    )
    .await
    .unwrap();
    drop(late_subscription);
    drop(subscription);
}
/// Cursor decides replay from the per-part `is_already_summarized` flag, so a
/// streamed thinking block must carry it on every frame — a delta without it
/// reads as raw chain of thought even after its start said otherwise.
#[test]
fn thinking_frames_carry_the_blocks_summarized_flag() {
    let mut response = ResponseInfo::new("model".into(), "msg".into());
    let mut frames = Vec::new();
    let mut send = |frame: pb::InferenceStreamResponse| frames.push(frame);
    for event in [
        ModelEvent::ThinkingStart { summarized: true },
        ModelEvent::ThinkingDelta("why".into()),
        ModelEvent::ThinkingEnd,
        ModelEvent::ThinkingSignature("sig".into()),
    ] {
        model_responses(&event, &mut response, None, &mut send);
    }
    let thinking: Vec<_> = frames
        .iter()
        .filter_map(|frame| match frame.response.as_ref() {
            Some(pb::inference_stream_response::Response::ThinkingPart(part)) => Some(part),
            _ => None,
        })
        .collect();
    assert_eq!(
        thinking.len(),
        3,
        "start is a boundary marker and must not become an empty reasoning frame"
    );
    for part in thinking {
        assert_eq!(
            part.is_already_summarized,
            Some(true),
            "every content frame of a summarized block must say so"
        );
    }
}

/// A provider that streams raw chain of thought must not claim it is already
/// summarized: the client would then replay the signature instead of the text.
#[test]
fn raw_reasoning_is_not_marked_as_summarized() {
    let mut response = ResponseInfo::new("model".into(), "msg".into());
    let mut frames = Vec::new();
    let mut send = |frame: pb::InferenceStreamResponse| frames.push(frame);
    model_responses(
        &ModelEvent::ThinkingStart { summarized: false },
        &mut response,
        None,
        &mut send,
    );
    model_responses(
        &ModelEvent::ThinkingDelta("raw".into()),
        &mut response,
        None,
        &mut send,
    );
    let summaries: Vec<_> = frames
        .iter()
        .filter_map(|frame| match frame.response.as_ref() {
            Some(pb::inference_stream_response::Response::ThinkingPart(part)) => {
                Some(part.is_already_summarized)
            }
            _ => None,
        })
        .collect();
    assert_eq!(
        summaries,
        vec![Some(false)],
        "a raw reasoning block must never claim to be summarized"
    );
}

/// The canonical message is what the client keeps instead of its own stream
/// buffer: it must carry the reasoning part's signature and model name, which
/// is exactly what the buffer path needs to keep a summarized part at all.
#[test]
fn the_canonical_message_keeps_the_signed_reasoning_part() {
    let mut response = ResponseInfo::new("plugin:p/w/claude".into(), "msg_1".into());
    let mut send = |_: pb::InferenceStreamResponse| {};
    for event in [
        ModelEvent::ThinkingStart { summarized: true },
        ModelEvent::ThinkingDelta("summary".into()),
        ModelEvent::ThinkingEnd,
        ModelEvent::ThinkingSignature("sig".into()),
        ModelEvent::TextStart,
        ModelEvent::TextDelta("Hi".into()),
        ModelEvent::TextEnd,
        ModelEvent::Done(crate::provider::FinishReason::Stop),
    ] {
        model_responses(&event, &mut response, None, &mut send);
    }
    assert!(response.is_finished());
    let info = response.finish().expect("a turn with output is canonical");
    assert_eq!(info.model, "plugin:p/w/claude");
    assert_eq!(info.messages.len(), 1);
    let assistant = &info.messages[0];
    assert_eq!(assistant.content.as_deref(), Some("Hi"));
    let part = assistant
        .reasoning_parts
        .first()
        .expect("reasoning must be kept");
    assert_eq!(part.text, "summary");
    assert_eq!(part.signature.as_deref(), Some("sig"));
    assert_eq!(part.model_name.as_deref(), Some("plugin:p/w/claude"));
}

/// An invocation that produced nothing sends no canonical message: an empty
/// assistant turn would replace the client's own error or cancellation path.
#[test]
fn an_empty_invocation_sends_no_canonical_message() {
    let mut response = ResponseInfo::new("model".into(), "msg".into());
    let mut send = |_: pb::InferenceStreamResponse| {};
    model_responses(
        &ModelEvent::Usage(Usage {
            input_tokens: Some(7),
            ..Default::default()
        }),
        &mut response,
        None,
        &mut send,
    );
    assert!(response.finish().is_none());
}

/// A tool call's canonical form has to match the streamed arguments exactly:
/// an object becomes `Struct` args, and anything the model emitted that is not
/// an object is kept verbatim as raw text.
#[test]
fn canonical_tool_calls_keep_object_and_raw_arguments() {
    let mut response = ResponseInfo::new("model".into(), "msg".into());
    let mut send = |_: pb::InferenceStreamResponse| {};
    for event in [
        ModelEvent::ToolCallStart {
            index: 0,
            call_id: "call-1".into(),
            name: "lookup".into(),
        },
        ModelEvent::ToolCallArgumentsDelta {
            index: 0,
            delta: r#"{"q":"a"}"#.into(),
        },
        ModelEvent::ToolCallEnd { index: 0 },
        ModelEvent::ToolCallStart {
            index: 1,
            call_id: "call-2".into(),
            name: "lookup".into(),
        },
        ModelEvent::ToolCallArgumentsDelta {
            index: 1,
            delta: "not json".into(),
        },
        ModelEvent::ToolCallEnd { index: 1 },
        ModelEvent::Done(crate::provider::FinishReason::ToolUse),
    ] {
        model_responses(&event, &mut response, None, &mut send);
    }
    let info = response.finish().expect("tool calls are output");
    let calls = &info.messages[0].tool_calls;
    assert_eq!(calls.len(), 2);
    assert!(calls[0].args.is_some(), "an object becomes Struct args");
    assert!(calls[0].raw_tool_call_args.is_none());
    assert!(calls[1].args.is_none(), "non-object stays raw text");
    assert_eq!(calls[1].raw_tool_call_args.as_deref(), Some("not json"));
}

/// A signature that follows a redacted part belongs to its own block: writing it
/// onto the opaque part would make `is_redacted` a lie and replay the redacted
/// payload as if it were readable reasoning.
#[test]
fn a_signature_after_redacted_reasoning_opens_its_own_part() {
    let mut response = ResponseInfo::new("model".into(), "msg".into());
    let mut send = |_: pb::InferenceStreamResponse| {};
    for event in [
        ModelEvent::RedactedThinking("opaque".into()),
        ModelEvent::ThinkingStart { summarized: true },
        ModelEvent::ThinkingDelta("visible".into()),
        ModelEvent::ThinkingEnd,
        ModelEvent::ThinkingSignature("sig".into()),
        ModelEvent::Done(crate::provider::FinishReason::Stop),
    ] {
        model_responses(&event, &mut response, None, &mut send);
    }
    let info = response.finish().expect("reasoning is output");
    let parts = &info.messages[0].reasoning_parts;
    assert_eq!(parts.len(), 2, "redacted and signed blocks stay separate");
    assert!(parts[0].is_redacted);
    assert!(
        parts[0].signature.is_none(),
        "opaque part takes no signature"
    );
    assert_eq!(parts[1].text, "visible");
    assert_eq!(parts[1].signature.as_deref(), Some("sig"));
}
