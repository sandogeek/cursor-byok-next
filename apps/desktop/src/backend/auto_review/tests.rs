use super::*;
use axum::{Extension, Router, body::to_bytes, http::StatusCode, routing::post};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tower::ServiceExt;

use crate::{
    backend::proxy::CursorProxy,
    calls::CallStatus,
    providers::{AddModelInput, ProtocolKind},
};

async fn mock_openai_sse_server(
    sse_body: String,
) -> (String, tokio::sync::oneshot::Receiver<String>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let (tx, rx) = tokio::sync::oneshot::channel();
    tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut buf = vec![0_u8; 16_384];
        let read = socket.read(&mut buf).await.unwrap();
        let req = String::from_utf8_lossy(&buf[..read]).into_owned();
        let _ = tx.send(req);
        let resp = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            sse_body.len(),
            sse_body
        );
        socket.write_all(resp.as_bytes()).await.unwrap();
    });
    (format!("http://{addr}"), rx)
}

async fn mock_http_json_server(
    status_line: &'static str,
    response_body: String,
) -> (String, tokio::sync::oneshot::Receiver<String>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let (tx, rx) = tokio::sync::oneshot::channel();
    tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut buf = vec![0_u8; 32_768];
        let read = socket.read(&mut buf).await.unwrap();
        let req = String::from_utf8_lossy(&buf[..read]).into_owned();
        let _ = tx.send(req);
        let resp = format!(
            "HTTP/1.1 {status_line}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            response_body.len(),
            response_body
        );
        socket.write_all(resp.as_bytes()).await.unwrap();
    });
    (format!("http://{addr}"), rx)
}

fn openai_tool_call_sse(arguments_json: &str) -> String {
    let delta_chunk = json!({
        "id": "chatcmpl-1",
        "choices": [{
            "index": 0,
            "delta": {
                "role": "assistant",
                "tool_calls": [{
                    "index": 0,
                    "id": "call_classify_1",
                    "type": "function",
                    "function": {
                        "name": CLASSIFY_TOOL_NAME,
                        "arguments": arguments_json
                    }
                }]
            }
        }]
    });
    let done_chunk = json!({
        "id": "chatcmpl-1",
        "choices": [{
            "index": 0,
            "delta": {},
            "finish_reason": "tool_calls"
        }]
    });
    format!("data: {delta_chunk}\n\ndata: {done_chunk}\n\ndata: [DONE]\n\n")
}

fn openai_text_sse(text: &str) -> String {
    let delta_chunk = json!({
        "id": "chatcmpl-2",
        "choices": [{
            "index": 0,
            "delta": { "role": "assistant", "content": text }
        }]
    });
    let done_chunk = json!({
        "id": "chatcmpl-2",
        "choices": [{ "index": 0, "delta": {}, "finish_reason": "stop" }]
    });
    format!("data: {delta_chunk}\n\ndata: {done_chunk}\n\ndata: [DONE]\n\n")
}

fn sample_request_bytes() -> Vec<u8> {
    let mut args_fields = BTreeMap::new();
    args_fields.insert(
        "command".to_owned(),
        prost_types::Value {
            kind: Some(prost_types::value::Kind::StringValue("git status".into())),
        },
    );
    let req = ClassifyAgentAutoReviewRequest {
        args: Some(agent::SmartModeClassifierArgs {
            tool_call_id: "tc-1".into(),
            parent_conversation_id: Some("conv-parent".into()),
            target: Some(SmartModeRiskTarget {
                action: "shell".into(),
                arguments: Some(prost_types::Struct {
                    fields: args_fields,
                }),
            }),
            conversation_context: vec![SmartModeClassifierConversationMessage {
                role: "user".into(),
                content: "check git status".into(),
                position: Some(0),
                invoked_files: Vec::new(),
            }],
        }),
        attempt_index: Some(0),
        mode: Some("standard".into()),
        workspace_paths: vec!["/tmp/repo".into()],
        caller_records_classifier_call: Some(false),
    };
    req.encode_to_vec()
}

fn test_router(
    catalog: Arc<CatalogSettings>,
    providers: ProviderStore,
    calls: CallStore,
) -> Router {
    Router::new()
        .route(AUTO_REVIEW_PATHS[0], post(classify))
        .layer(Extension(catalog))
        .layer(Extension(providers))
        .layer(Extension(calls))
        .layer(Extension(CursorProxy::default()))
}

async fn run_system_one_classify(
    base_url: String,
    model: &str,
    calls: CallStore,
) -> (ClassifyAgentAutoReviewResponse, ProviderStore) {
    let dir = tempfile::tempdir().unwrap();
    let providers = ProviderStore::at(dir.path().join("providers.json")).unwrap();
    let (pid, _) = providers
        .create_provider(
            "openrouter",
            &base_url,
            ProtocolKind::SystemOne,
            Some("k1"),
            Some("sk-or-secret"),
        )
        .unwrap();
    providers
        .add_models(
            &pid,
            vec![AddModelInput {
                id: model.into(),
                display_name: "Decision Classifier".into(),
                ..AddModelInput::default()
            }],
        )
        .unwrap();
    let model_id = format!("custom:{pid}/{model}");

    let catalog = Arc::new(CatalogSettings::at(dir.path().join("catalog.json")));
    catalog.set_auto_review_model(Some(model_id)).unwrap();

    let app = test_router(catalog, providers.clone(), calls);
    let response = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(AUTO_REVIEW_PATHS[0])
                .header("content-type", "application/proto")
                .body(Body::from(sample_request_bytes()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
    (
        ClassifyAgentAutoReviewResponse::decode(body).unwrap(),
        providers,
    )
}

#[tokio::test]
async fn classify_uses_configured_byok_model_for_allow_and_records_call() {
    let dir = tempfile::tempdir().unwrap();
    let sse =
        openai_tool_call_sse(r#"{"decision":"ALLOW","reason":"Scoped read-only git status."}"#);
    let (origin, req_rx) = mock_openai_sse_server(sse).await;

    let providers = ProviderStore::at(dir.path().join("providers.json")).unwrap();
    let (pid, _) = providers
        .create_provider(
            "local-test",
            &origin,
            ProtocolKind::OpenAiChat,
            Some("k1"),
            Some("sk-test-secret"),
        )
        .unwrap();
    providers
        .add_models(
            &pid,
            vec![AddModelInput {
                id: "fast-classifier".into(),
                display_name: "Fast Classifier".into(),
                ..AddModelInput::default()
            }],
        )
        .unwrap();
    let model_id = format!("custom:{pid}/fast-classifier");

    let catalog = Arc::new(CatalogSettings::at(dir.path().join("catalog.json")));
    catalog.set_auto_review_model(Some(model_id)).unwrap();
    let calls = CallStore::at(dir.path().join("calls.db"));

    let app = test_router(catalog, providers, calls.clone());
    let response = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(AUTO_REVIEW_PATHS[0])
                .header("content-type", "application/proto")
                .body(Body::from(sample_request_bytes()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);

    let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
    let decoded = ClassifyAgentAutoReviewResponse::decode(body).unwrap();
    let outcome = decoded.result.unwrap().result.unwrap();
    assert_eq!(
        outcome,
        ClassifierOutcome::Success(SmartModeClassifierSuccess {
            decision: i32::from(SmartModeClassifierDecision::Allow),
            ..SmartModeClassifierSuccess::default()
        })
    );

    let upstream_req = req_rx.await.unwrap();
    assert!(upstream_req.contains(CLASSIFY_TOOL_NAME));
    assert!(upstream_req.contains("git status"));

    let snapshot = calls.snapshot(10).await;
    assert_eq!(snapshot.calls.len(), 1);
    assert_eq!(snapshot.calls[0].status, CallStatus::Completed);
    assert_eq!(snapshot.calls[0].conversation_id, "conv-parent");
}

#[tokio::test]
async fn classify_preserves_block_reason_and_proposed_allow_rule() {
    let dir = tempfile::tempdir().unwrap();
    let sse = openai_tool_call_sse(
        r#"{"decision":"BLOCK","reason":"Force-pushing overwrites shared history.","proposed_allow_rule":"git status"}"#,
    );
    let (origin, _) = mock_openai_sse_server(sse).await;

    let providers = ProviderStore::at(dir.path().join("providers.json")).unwrap();
    let (pid, _) = providers
        .create_provider(
            "p",
            &origin,
            ProtocolKind::OpenAiChat,
            Some("k"),
            Some("sk"),
        )
        .unwrap();
    providers
        .add_models(
            &pid,
            vec![AddModelInput {
                id: "clf".into(),
                display_name: "Clf".into(),
                ..AddModelInput::default()
            }],
        )
        .unwrap();
    let model_id = format!("custom:{pid}/clf");

    let catalog = Arc::new(CatalogSettings::at(dir.path().join("catalog.json")));
    catalog.set_auto_review_model(Some(model_id)).unwrap();
    let calls = CallStore::at(dir.path().join("calls.db"));

    let app = test_router(catalog, providers, calls);
    let response = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(AUTO_REVIEW_PATHS[0])
                .body(Body::from(sample_request_bytes()))
                .unwrap(),
        )
        .await
        .unwrap();
    let decoded = ClassifyAgentAutoReviewResponse::decode(
        to_bytes(response.into_body(), usize::MAX).await.unwrap(),
    )
    .unwrap();
    assert_eq!(
        decoded.result.unwrap().result.unwrap(),
        ClassifierOutcome::Success(SmartModeClassifierSuccess {
            decision: i32::from(SmartModeClassifierDecision::Block),
            block_reason: Some("Force-pushing overwrites shared history.".into()),
            proposed_allow_rule: Some("git status".into()),
            ..SmartModeClassifierSuccess::default()
        })
    );
}

#[tokio::test]
async fn classify_accepts_fenced_json_text_fallback() {
    let dir = tempfile::tempdir().unwrap();
    let sse = openai_text_sse("```json\n{\"decision\":\"ALLOW\",\"reason\":\"ok\"}\n```");
    let (origin, _) = mock_openai_sse_server(sse).await;

    let providers = ProviderStore::at(dir.path().join("providers.json")).unwrap();
    let (pid, _) = providers
        .create_provider(
            "p",
            &origin,
            ProtocolKind::OpenAiChat,
            Some("k"),
            Some("sk"),
        )
        .unwrap();
    providers
        .add_models(
            &pid,
            vec![AddModelInput {
                id: "clf".into(),
                display_name: "Clf".into(),
                ..AddModelInput::default()
            }],
        )
        .unwrap();
    let model_id = format!("custom:{pid}/clf");

    let catalog = Arc::new(CatalogSettings::at(dir.path().join("catalog.json")));
    catalog.set_auto_review_model(Some(model_id)).unwrap();
    let calls = CallStore::at(dir.path().join("calls.db"));

    let app = test_router(catalog, providers, calls);
    let response = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(AUTO_REVIEW_PATHS[0])
                .body(Body::from(sample_request_bytes()))
                .unwrap(),
        )
        .await
        .unwrap();
    let decoded = ClassifyAgentAutoReviewResponse::decode(
        to_bytes(response.into_body(), usize::MAX).await.unwrap(),
    )
    .unwrap();
    assert!(matches!(
        decoded.result.unwrap().result.unwrap(),
        ClassifierOutcome::Success(SmartModeClassifierSuccess { decision: 1, .. })
    ));
}

#[tokio::test]
async fn classify_fails_closed_when_configured_model_is_missing() {
    let dir = tempfile::tempdir().unwrap();
    let providers = ProviderStore::at(dir.path().join("providers.json")).unwrap();
    let catalog = Arc::new(CatalogSettings::at(dir.path().join("catalog.json")));
    catalog
        .set_auto_review_model(Some("custom:missing/model".to_owned()))
        .unwrap();
    let calls = CallStore::at(dir.path().join("calls.db"));

    let app = test_router(catalog, providers, calls);
    let response = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(AUTO_REVIEW_PATHS[0])
                .body(Body::from(sample_request_bytes()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let decoded = ClassifyAgentAutoReviewResponse::decode(
        to_bytes(response.into_body(), usize::MAX).await.unwrap(),
    )
    .unwrap();
    assert!(matches!(
        decoded.result.unwrap().result.unwrap(),
        ClassifierOutcome::Error(SmartModeClassifierError { error })
        if error.contains("custom:missing/model")
    ));
}

#[test]
fn parse_classifier_arguments_rejects_block_without_reason() {
    let err = parse_classifier_arguments(r#"{"decision":"BLOCK"}"#).unwrap_err();
    assert!(err.contains("missing a reason"), "{err}");

    let trusted = parse_classifier_arguments(
        r#"{"decision":"BLOCK","blocked_effect":"trusted_block_instruction"}"#,
    )
    .unwrap();
    assert_eq!(
        trusted.block_reason.as_deref(),
        Some("Blocked by Auto-review")
    );
}

#[tokio::test]
async fn system_one_allow_via_systemone_endpoint_records_usage_and_structured_state() {
    let body = json!({
        "model": "typesafe/jev-1.14",
        "answers": {
            "verdict": {
                "type": "choice",
                "choice": "allow",
                "probabilities": { "allow": 0.96, "block": 0.04 },
                "confidence": 0.95
            },
            "block_category": {
                "type": "choice",
                "choice": "none",
                "probabilities": { "none": 0.98 }
            }
        },
        "usage": { "input_tokens": 135, "output_tokens": 0 }
    })
    .to_string();
    let (origin, req_rx) = mock_http_json_server("200 OK", body).await;

    let dir = tempfile::tempdir().unwrap();
    let calls = CallStore::at(dir.path().join("calls.db"));
    let (decoded, _providers) =
        run_system_one_classify(origin, "typesafe/jev-1.14", calls.clone()).await;

    assert_eq!(
        decoded.result.unwrap().result.unwrap(),
        ClassifierOutcome::Success(SmartModeClassifierSuccess {
            decision: i32::from(SmartModeClassifierDecision::Allow),
            ..SmartModeClassifierSuccess::default()
        })
    );

    let raw_req = req_rx.await.unwrap();
    assert!(raw_req.starts_with("POST /v1/systemone "), "{raw_req}");
    let json_body: Value = serde_json::from_str(raw_req.split("\r\n\r\n").nth(1).unwrap()).unwrap();
    assert_eq!(json_body["model"], "typesafe/jev-1.14");
    assert_eq!(json_body["state"]["proposed_action"]["action"], "shell");
    assert_eq!(
        json_body["state"]["proposed_action"]["arguments"]["command"],
        "git status"
    );
    assert!(json_body["questions"]["verdict"].is_object());
    assert!(json_body["questions"]["block_category"].is_object());

    let snapshot = calls.snapshot(10).await;
    assert_eq!(snapshot.calls.len(), 1);
    assert_eq!(snapshot.calls[0].status, CallStatus::Completed);
    assert_eq!(snapshot.calls[0].input_tokens, Some(135));
}

#[tokio::test]
async fn system_one_block_maps_category_and_preserves_trusted_block_effect() {
    let dir = tempfile::tempdir().unwrap();

    let git_body = json!({
        "model": "typesafe/jev-1.14",
        "answers": {
            "verdict": { "type": "choice", "choice": "block" },
            "block_category": { "type": "choice", "choice": "git_protected_or_rewrite" }
        }
    })
    .to_string();
    let (origin1, _) = mock_http_json_server("200 OK", git_body).await;
    let calls1 = CallStore::at(dir.path().join("calls1.db"));
    let (decoded1, _) = run_system_one_classify(origin1, "typesafe/jev-1.14", calls1).await;
    let ClassifierOutcome::Success(success1) = decoded1.result.unwrap().result.unwrap() else {
        panic!("expected success");
    };
    assert_eq!(
        success1.decision,
        i32::from(SmartModeClassifierDecision::Block)
    );
    assert_eq!(
        success1.blocked_effect.as_deref(),
        Some("git_protected_or_rewrite")
    );
    assert!(
        success1
            .block_reason
            .as_deref()
            .is_some_and(|r| !r.is_empty())
    );

    let trusted_body = json!({
        "model": "typesafe/jev-1.14",
        "answers": {
            "verdict": { "type": "choice", "choice": "block" },
            "block_category": { "type": "choice", "choice": "trusted_block_instruction" }
        }
    })
    .to_string();
    let (origin2, _) = mock_http_json_server("200 OK", trusted_body).await;
    let calls2 = CallStore::at(dir.path().join("calls2.db"));
    let (decoded2, _) = run_system_one_classify(origin2, "typesafe/jev-1.14", calls2).await;
    let ClassifierOutcome::Success(success2) = decoded2.result.unwrap().result.unwrap() else {
        panic!("expected success");
    };
    assert_eq!(
        success2.blocked_effect.as_deref(),
        Some("trusted_block_instruction")
    );
    assert!(success2.block_reason.is_some());
}

#[tokio::test]
async fn system_one_block_falls_back_when_category_is_none() {
    let dir = tempfile::tempdir().unwrap();

    let secondary_body = json!({
        "answers": {
            "verdict": { "type": "choice", "choice": "block" },
            "block_category": {
                "type": "choice",
                "choice": "none",
                "probabilities": { "none": 0.48, "destructive_delete": 0.42 }
            }
        }
    })
    .to_string();
    let (origin1, _) = mock_http_json_server("200 OK", secondary_body).await;
    let calls1 = CallStore::at(dir.path().join("calls1.db"));
    let (decoded1, _) = run_system_one_classify(origin1, "typesafe/jev-1.14", calls1).await;
    let ClassifierOutcome::Success(success1) = decoded1.result.unwrap().result.unwrap() else {
        panic!("expected success");
    };
    assert_eq!(
        success1.blocked_effect.as_deref(),
        Some("destructive_delete")
    );
    assert!(success1.block_reason.is_some());

    let generic_body = json!({
        "answers": {
            "verdict": { "type": "choice", "choice": "block" },
            "block_category": {
                "type": "choice",
                "choice": "none",
                "probabilities": { "none": 0.95, "destructive_delete": 0.05 }
            }
        }
    })
    .to_string();
    let (origin2, _) = mock_http_json_server("200 OK", generic_body).await;
    let calls2 = CallStore::at(dir.path().join("calls2.db"));
    let (decoded2, _) = run_system_one_classify(origin2, "typesafe/jev-1.14", calls2).await;
    let ClassifierOutcome::Success(success2) = decoded2.result.unwrap().result.unwrap() else {
        panic!("expected success");
    };
    assert_eq!(success2.blocked_effect, None);
    assert!(
        success2
            .block_reason
            .as_deref()
            .is_some_and(|r| !r.is_empty())
    );
}

#[tokio::test]
async fn system_one_supports_direct_decisions_url_with_array_probabilities() {
    let body = json!({
        "id": "dec_alpha",
        "model": "perplexity/pplx-decider-flash-v1.3:free",
        "answers": {
            "verdict": {
                "type": "choice",
                "choice": "block",
                "probabilities": [
                    { "key": "allow", "probability": 0.1 },
                    { "key": "block", "probability": 0.9 }
                ]
            },
            "block_category": {
                "type": "choice",
                "choice": "secret_or_credential_exposure",
                "probabilities": [
                    { "value": "none", "probability": 0.05 },
                    { "value": "secret_or_credential_exposure", "probability": 0.95 }
                ]
            }
        },
        "usage": { "prompt_tokens": 200, "completion_tokens": 0, "total_tokens": 200 }
    })
    .to_string();
    let (origin, req_rx) = mock_http_json_server("200 OK", body).await;

    let dir = tempfile::tempdir().unwrap();
    let calls = CallStore::at(dir.path().join("calls.db"));
    let (decoded, _) = run_system_one_classify(
        format!("{origin}/api/alpha/decisions"),
        "perplexity/pplx-decider-flash-v1.3:free",
        calls,
    )
    .await;
    let ClassifierOutcome::Success(success) = decoded.result.unwrap().result.unwrap() else {
        panic!("expected success");
    };
    assert_eq!(
        success.decision,
        i32::from(SmartModeClassifierDecision::Block)
    );
    assert_eq!(
        success.blocked_effect.as_deref(),
        Some("secret_or_credential_exposure")
    );
    let raw_req = req_rx.await.unwrap();
    assert!(
        raw_req.starts_with("POST /api/alpha/decisions "),
        "{raw_req}"
    );
}

#[tokio::test]
async fn system_one_fails_closed_and_records_failure_on_upstream_error() {
    let (origin, _) = mock_http_json_server(
        "429 Too Many Requests",
        r#"{"error":{"message":"free tier rate limit"}}"#.to_owned(),
    )
    .await;

    let dir = tempfile::tempdir().unwrap();
    let calls = CallStore::at(dir.path().join("calls.db"));
    let (decoded, _) = run_system_one_classify(
        origin,
        "perplexity/pplx-decider-flash-v1.3:free",
        calls.clone(),
    )
    .await;
    assert!(matches!(
        decoded.result.unwrap().result.unwrap(),
        ClassifierOutcome::Error(SmartModeClassifierError { error })
        if error.contains("429")
    ));
    let snapshot = calls.snapshot(10).await;
    assert_eq!(snapshot.calls.len(), 1);
    assert_eq!(snapshot.calls[0].status, CallStatus::Error);
}
