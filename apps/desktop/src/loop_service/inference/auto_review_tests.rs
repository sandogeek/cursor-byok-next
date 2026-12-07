use super::*;

async fn next_prompt_metadata(
    service: &InferenceService,
    model_id: &str,
    request_id: &str,
) -> pb::RunInferencePromptModelMetadata {
    let make_run_request = || pb::RunInferenceClientMessage {
        message: Some(pb::run_inference_client_message::Message::RunRequest(
            pb::RunInferenceRunRequest {
                conversation_id: "conv-ar".into(),
                requested_model: Some(pb::InferenceRequestedModel {
                    model_id: model_id.to_owned(),
                    ..Default::default()
                }),
                ..Default::default()
            },
        )),
    };

    let InferenceRoute::Local(run) = service
        .begin(request_id, &make_run_request())
        .await
        .unwrap()
    else {
        panic!("expected local run");
    };
    let (mut receiver, _sub) = service.subscribe(request_id.into(), Arc::clone(&run));
    run.append(0, make_run_request()).await.unwrap();
    let frame = receiver.recv().await.unwrap();
    let ready: pb::RunInferenceServerMessage = protocol::decode_unary(&frame).unwrap();
    let Some(pb::run_inference_server_message::Message::RunReady(ready)) = ready.message else {
        panic!("expected RunReady");
    };
    ready.prompt_model_metadata.unwrap()
}

#[tokio::test]
async fn active_auto_review_model_enables_smart_mode_classifier_in_run_ready() {
    let root = tempfile::tempdir().unwrap();
    let providers = ProviderStore::at(root.path().join("providers.json")).unwrap();
    let (pid, _) = providers
        .create_provider(
            "aihub",
            "https://aihub.example/v1",
            crate::providers::ProtocolKind::OpenAiChat,
            Some("k1"),
            Some("sk-custom-secret-1234"),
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
    let full_id = format!("custom:{pid}/gpt-5");
    let (tx, rx) = tokio::sync::watch::channel(Some(full_id.clone()));
    let service = InferenceService::with_auto_review(
        providers.clone(),
        KnowledgeService::with_root(root.path().join("rules")).unwrap(),
        CallStore::at(root.path().join("calls.db")),
        rx,
    );

    let metadata = next_prompt_metadata(&service, &full_id, "ar-enabled").await;
    assert_eq!(metadata.smart_mode_classifier_mode, Some(true));
    assert_eq!(metadata.smart_mode_classifier_shadow_mode, Some(false));
    assert_eq!(metadata.smart_mode_classifier_invoked_files, Some(true));

    // Selecting a missing model disables the classifier bits safely.
    let _ = tx.send(Some("custom:missing/model".into()));
    let metadata2 = next_prompt_metadata(&service, &full_id, "ar-missing").await;
    assert_eq!(metadata2.smart_mode_classifier_mode, None);

    // Selecting a System One decision model also activates the classifier bits.
    providers
        .add_models(
            &pid,
            vec![crate::providers::AddModelInput {
                id: "typesafe/jev-1.14".into(),
                display_name: "Jev 1.14".into(),
                protocol: Some(crate::providers::ProtocolKind::SystemOne),
                ..Default::default()
            }],
        )
        .unwrap();
    let _ = tx.send(Some(format!("custom:{pid}/typesafe/jev-1.14")));
    let metadata3 = next_prompt_metadata(&service, &full_id, "ar-system-one").await;
    assert_eq!(metadata3.smart_mode_classifier_mode, Some(true));
    assert_eq!(metadata3.smart_mode_classifier_shadow_mode, Some(false));
    assert_eq!(metadata3.smart_mode_classifier_invoked_files, Some(true));
}
