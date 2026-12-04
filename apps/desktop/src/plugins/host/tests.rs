use super::*;
use crate::model::{ModelRequest, ModelSpec, PromptSpec};
use futures_util::StreamExt;
use std::{
    sync::atomic::{AtomicBool, AtomicUsize, Ordering},
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    sync::Notify,
};

const MAGPIE: &str = "dev.cursorbyoknext.plugins.magpie";
const FAKE_KEY: &str = "integration-test-placeholder-key";

async fn fake_gateway() -> (
    String,
    Arc<AtomicBool>,
    Arc<AtomicUsize>,
    tokio::task::JoinHandle<()>,
) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let offline = Arc::new(AtomicBool::new(false));
    let calls = Arc::new(AtomicUsize::new(0));
    let task = tokio::spawn({
        let offline = Arc::clone(&offline);
        let calls = Arc::clone(&calls);
        async move {
            loop {
                let (socket, _) = listener.accept().await.unwrap();
                let mut socket = BufReader::new(socket);
                let mut request = String::new();
                while socket.read_line(&mut request).await.unwrap() > 0 {
                    if request.ends_with("\r\n\r\n") {
                        break;
                    }
                }
                assert!(request.starts_with("GET /v1/models HTTP/1.1\r\n"));
                assert!(request.contains(&format!("Bearer {FAKE_KEY}")));
                calls.fetch_add(1, Ordering::Relaxed);
                let (status, body) = if offline.load(Ordering::Relaxed) {
                    (
                        "503 Service Unavailable",
                        format!("untrusted response containing {FAKE_KEY}"),
                    )
                } else {
                    ("200 OK", r#"{"data":[{"id":"openai/gpt-5","magpie_label":"GPT-5","max_output_tokens":8192,"native_endpoints":["/v1/responses"]},{"id":"openai/gpt-5","display_name":"duplicate"},{"id":"media","kind":"image"},{"id":"video","kind":"video"}]}"#.into())
                };
                let response = format!(
                    "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                socket
                    .get_mut()
                    .write_all(response.as_bytes())
                    .await
                    .unwrap();
            }
        }
    });
    (origin, offline, calls, task)
}

#[tokio::test]
async fn magpie_catalog_through_quickjs() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("data");
    let host = PluginHost::new(
        PluginCatalog::for_test(temp.path()),
        PluginDataStore::at(root.clone()).unwrap(),
    );
    let initial = host.snapshot().await;
    assert!(
        initial.runtime_ready && initial.plugins.iter().any(|plugin| plugin.id == MAGPIE),
        "{initial:?}"
    );
    let (origin, offline, calls, server) = fake_gateway().await;
    let (second, _, second_calls, second_server) = fake_gateway().await;
    let submit = |origin: String| {
        host.form_submit(
            MAGPIE,
            "gateway",
            "connect",
            serde_json::json!({
                "base-url": format!("{origin}/ignored"), "api-key": FAKE_KEY,
            }),
        )
    };
    assert_eq!(submit(origin.clone()).await.unwrap().added, 1);
    let snapshot = host.snapshot().await;
    let model = &snapshot.plugins[0].providers[0].models[0];
    assert_eq!(model.display_name, "GPT-5");
    assert_eq!(model.max_output_tokens, Some(8192));
    assert_eq!(
        host.inner
            .catalogs
            .all()
            .await
            .values()
            .next()
            .unwrap()
            .models[0]
            .private_data["nativeEndpoints"][0],
        "/v1/responses"
    );
    assert!(model.id.ends_with("/openai/gpt-5"));
    assert_eq!(snapshot.plugins[0].providers[0].models.len(), 1);
    assert_eq!(
        snapshot.plugins[0].resources[0].resources[0].display_name,
        origin
    );
    assert_eq!(calls.load(Ordering::Relaxed), 1);

    offline.store(true, Ordering::Relaxed);
    host.refresh_catalog(MAGPIE, "magpie").await.unwrap();
    let stale = host.snapshot().await;
    let provider = &stale.plugins[0].providers[0];
    assert_eq!(provider.models[0].id, model.id);
    assert!(
        provider
            .catalog_error
            .as_deref()
            .is_some_and(|error| error.contains("503"))
    );
    assert!(!serde_json::to_string(&stale).unwrap().contains(FAKE_KEY));
    assert_eq!(calls.load(Ordering::Relaxed), 2);

    assert_eq!(submit(second).await.unwrap().added, 1);
    let merged = host.snapshot().await;
    assert_eq!(merged.plugins[0].providers[0].models.len(), 2);
    assert_eq!(calls.load(Ordering::Relaxed), 2);
    assert_eq!(second_calls.load(Ordering::Relaxed), 1);
    let gateway = &merged.plugins[0].resources[0].resources[0];
    host.delete_resource(MAGPIE, "gateway", &gateway.id)
        .await
        .unwrap();
    let removed = host.snapshot().await;
    assert_eq!(removed.plugins[0].providers[0].models.len(), 1);
    assert!(removed.plugins[0].providers[0].catalog_error.is_none());

    std::fs::write(
        root.join(MAGPIE).join("resources-gateway.json"),
        b"invalid JSON",
    )
    .unwrap();
    let degraded = host.snapshot().await;
    assert!(degraded.plugins[0].resources[0].storage_error.is_some());
    server.abort();
    second_server.abort();
}

const CONTRACT_PLUGIN: &str = "dev.example.contract";

/// A plugin that is not Magpie, lists its catalog from a path of its own
/// choosing, and interprets the failure itself. The host must give it the same
/// wording it gives Magpie for the same observed status.
const CONTRACT_PLUGIN_JS: &str = r#"import { defineProviderPlugin } from "cursor-byok-next:plugin";
export default defineProviderPlugin({
  providers: [{
    id: "endpoint",
    displayName: "Endpoint",
    providerType: "contract",
    resourceType: "endpoint",
    models: {
      catalog: "live",
      async list({ resource }, context) {
        const data = resource.privateData;
        const response = await context.network.fetch(`${data.origin}${data.path}`, {
          method: "GET",
          headers: { authorization: `Bearer ${data.apiKey}` },
        });
        if (response.status < 200 || response.status >= 300) {
          throw new Error(`the endpoint answered HTTP ${response.status}`);
        }
        return JSON.parse(response.body).data;
      },
    },
    async invoke() { return { status: "completed" }; },
  }],
  resources: [{
    type: "endpoint",
    displayName: "Endpoints",
    add: [{
      type: "form",
      id: "connect",
      displayName: "Connect",
      fields: [
        { id: "base-url", label: "URL", type: "url", required: true },
        { id: "path", label: "Catalog path", type: "text", required: true },
        { id: "api-key", label: "Key", type: "secret", required: true },
      ],
      submit(values) {
        const origin = new URL(values["base-url"]).origin;
        return Promise.resolve([{
          key: origin,
          privateData: { origin, path: values.path, apiKey: values["api-key"] },
        }]);
      },
    }],
    present(resource) { return { displayName: resource.privateData.origin }; },
    remove(resource, context) {
      return context.network.fetch(`${resource.privateData.origin}/revoked`, { method: "POST" })
        .then((response) => {
          if (response.status < 200 || response.status >= 300) {
            throw new Error(`revoke answered HTTP ${response.status}`);
          }
        });
    },
  }],
});
"#;

fn write_contract_plugin_archive(dest: &std::path::Path) {
    use std::io::Write as _;
    let opts = zip::write::SimpleFileOptions::default();
    let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"></svg>"#;
    let mut writer = zip::ZipWriter::new(std::fs::File::create(dest).unwrap());
    for (name, bytes) in [
        (
            "plugin.json",
            serde_json::json!({
                "apiVersion": 1,
                "id": CONTRACT_PLUGIN,
                "name": "Contract",
                "version": "1.0.0",
                "icon": "assets/icon.svg",
                "entry": "main.js",
                "permissions": { "network": [], "resourceOrigin": true }
            })
            .to_string()
            .into_bytes(),
        ),
        ("assets/icon.svg", svg.to_vec()),
        ("main.js", CONTRACT_PLUGIN_JS.as_bytes().to_vec()),
    ] {
        writer.start_file(name, opts).unwrap();
        writer.write_all(&bytes).unwrap();
    }
    writer.finish().unwrap();
}

/// Answers every request with `status`, recording the path it was asked for.
async fn status_gateway(
    status_line: &'static str,
) -> (
    String,
    Arc<tokio::sync::Mutex<Vec<String>>>,
    tokio::task::JoinHandle<()>,
) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let paths = Arc::new(tokio::sync::Mutex::new(Vec::new()));
    let task = tokio::spawn({
        let paths = Arc::clone(&paths);
        async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    return;
                };
                let mut request = Vec::new();
                let mut buffer = [0_u8; 1024];
                while !request.windows(4).any(|window| window == b"\r\n\r\n") {
                    match socket.read(&mut buffer).await {
                        Ok(0) | Err(_) => break,
                        Ok(read) => request.extend_from_slice(&buffer[..read]),
                    }
                }
                let text = String::from_utf8_lossy(&request);
                let path = text.split(' ').nth(1).unwrap_or_default().to_owned();
                paths.lock().await.push(path);
                let body = "the gateway is unhappy";
                let response = format!(
                    "HTTP/1.1 {status_line}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = socket.write_all(response.as_bytes()).await;
            }
        }
    });
    (origin, paths, task)
}

#[tokio::test]
async fn a_non_magpie_plugin_gets_the_hosts_status_wording_for_its_own_catalog_path() {
    let temp = tempfile::tempdir().unwrap();
    let host = PluginHost::for_test(temp.path()).unwrap();
    let archive = temp.path().join("contract.byokplugin");
    write_contract_plugin_archive(&archive);
    host.install_package(&archive, super::super::RestoreRetained::Discard, None)
        .await
        .unwrap();

    let (origin, requested, server) = status_gateway("500 Internal Server Error").await;
    for path in ["/models", "/api/gateway/v1/models"] {
        host.form_submit(
            CONTRACT_PLUGIN,
            "endpoint",
            "connect",
            serde_json::json!({ "base-url": origin, "path": path, "api-key": FAKE_KEY }),
        )
        .await
        .unwrap();
        let snapshot = host.snapshot().await;
        let plugin = snapshot
            .plugins
            .iter()
            .find(|plugin| plugin.id == CONTRACT_PLUGIN)
            .unwrap();
        let error = plugin.providers[0]
            .catalog_error
            .as_deref()
            .expect("a rejected catalog is reported");
        // The same host wording Magpie gets: the plugin names the path, the
        // status is what the host observed, and nothing of the body leaks.
        assert!(
            error.ends_with("plugin.error.http_status (status=500)"),
            "path {path}: {error}"
        );
        assert!(!error.contains(FAKE_KEY), "path {path}: {error}");
        assert!(!error.contains("unhappy"), "path {path}: {error}");
    }
    assert_eq!(
        requested.lock().await.clone(),
        vec!["/models".to_owned(), "/api/gateway/v1/models".to_owned()],
        "the plugin chose both paths; the host followed them without changing its own behaviour"
    );
    server.abort();
}

#[tokio::test]
async fn deleting_a_resource_runs_the_plugins_revoke_hook_and_deletes_anyway() {
    let temp = tempfile::tempdir().unwrap();
    let host = PluginHost::for_test(temp.path()).unwrap();
    let archive = temp.path().join("contract.byokplugin");
    write_contract_plugin_archive(&archive);
    host.install_package(&archive, super::super::RestoreRetained::Discard, None)
        .await
        .unwrap();

    let (origin, requested, server) = status_gateway("500 Internal Server Error").await;
    host.form_submit(
        CONTRACT_PLUGIN,
        "endpoint",
        "connect",
        serde_json::json!({ "base-url": origin, "path": "/models", "api-key": FAKE_KEY }),
    )
    .await
    .unwrap();
    let (resource_id, can_remove) = {
        let snapshot = host.snapshot().await;
        let plugin = snapshot
            .plugins
            .iter()
            .find(|plugin| plugin.id == CONTRACT_PLUGIN)
            .expect("the contract plugin is installed");
        (
            plugin.resources[0].resources[0].id.clone(),
            plugin.resources[0].can_remove,
        )
    };
    assert!(can_remove, "the plugin declares an upstream revoke hook");

    host.delete_resource(CONTRACT_PLUGIN, "endpoint", &resource_id)
        .await
        .unwrap();

    assert_eq!(
        requested.lock().await.clone(),
        vec!["/models".to_owned(), "/revoked".to_owned()],
        "the host runs the declared revoke hook before deleting"
    );
    let after = host.snapshot().await;
    let plugin = after
        .plugins
        .iter()
        .find(|plugin| plugin.id == CONTRACT_PLUGIN)
        .unwrap();
    assert!(
        plugin.resources[0].resources.is_empty(),
        "a failing revoke does not block the local delete"
    );
    server.abort();
}

async fn invocation_gateway(
    endpoint: &'static str,
    events: &'static str,
) -> (
    String,
    Arc<tokio::sync::Mutex<Vec<serde_json::Value>>>,
    Arc<Notify>,
    Arc<Notify>,
    tokio::task::JoinHandle<()>,
) {
    invocation_gateway_with_status(endpoint, events, 200).await
}

async fn invocation_gateway_with_status(
    endpoint: &'static str,
    events: &'static str,
    status: u16,
) -> (
    String,
    Arc<tokio::sync::Mutex<Vec<serde_json::Value>>>,
    Arc<Notify>,
    Arc<Notify>,
    tokio::task::JoinHandle<()>,
) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let requests = Arc::new(tokio::sync::Mutex::new(Vec::new()));
    let received = Arc::new(Notify::new());
    let disconnected = Arc::new(Notify::new());
    let task = tokio::spawn({
        let requests = Arc::clone(&requests);
        let received = Arc::clone(&received);
        let disconnected = Arc::clone(&disconnected);
        async move {
            loop {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut header = vec![0_u8; 16 * 1024];
                let read = socket.read(&mut header).await.unwrap();
                let text = String::from_utf8_lossy(&header[..read]);
                if text.starts_with("GET /v1/models ") {
                    let body = format!(
                        r#"{{"data":[{{"id":"model","display_name":"Model","native_endpoints":["{endpoint}"]}}]}}"#
                    );
                    let response = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    socket.write_all(response.as_bytes()).await.unwrap();
                    continue;
                }
                assert!(text.starts_with(&format!("POST {endpoint} ")), "{text}");
                let body_start = text.find("\r\n\r\n").unwrap() + 4;
                let body: serde_json::Value = serde_json::from_str(&text[body_start..]).unwrap();
                requests.lock().await.push(body);
                received.notify_waiters();
                let (status_line, extra_headers) = if status == 200 {
                    ("HTTP/1.1 200 OK", "Content-Type: text/event-stream\r\n")
                } else {
                    (
                        "HTTP/1.1 401 Unauthorized",
                        "Content-Type: text/plain\r\nContent-Length: 12\r\n",
                    )
                };
                socket
                    .write_all(
                        format!("{status_line}\r\n{extra_headers}Connection: close\r\n\r\n")
                            .as_bytes(),
                    )
                    .await
                    .unwrap();
                if socket.write_all(events.as_bytes()).await.is_err() {
                    disconnected.notify_waiters();
                    continue;
                }
                if status != 200 {
                    disconnected.notify_waiters();
                    continue;
                }
                let mut buffer = [0_u8; 1024];
                while socket.read(&mut buffer).await.unwrap_or(0) > 0 {}
                disconnected.notify_waiters();
            }
        }
    });
    (origin, requests, received, disconnected, task)
}

async fn configured_invocation_host(
    root: &std::path::Path,
    origin: String,
) -> (PluginHost, String) {
    std::fs::create_dir_all(root).unwrap();
    let host = PluginHost::new(
        PluginCatalog::for_test(root),
        PluginDataStore::at(root.join("data")).unwrap(),
    );
    host.form_submit(
        MAGPIE,
        "gateway",
        "connect",
        serde_json::json!({"base-url": origin, "api-key": FAKE_KEY}),
    )
    .await
    .unwrap();
    let model_id = host.configured_models().await[0].id.clone();
    (host, model_id)
}

fn invocation(model_id: &str, parts: Vec<crate::model::ContentPart>) -> ModelInvocation {
    ModelInvocation {
        call_id: "call".into(),
        run_id: "run".into(),
        conversation_id: "conversation".into(),
        provider_call_index: 0,
        request: ModelRequest {
            prompt: PromptSpec {
                instructions: String::new(),
                tools: Vec::new(),
            },
            model: ModelSpec::new(model_id),
            history: vec![crate::model::ProjectedMessage {
                message_id: "message".into(),
                role: crate::model::Role::User,
                content: crate::model::ProjectedContent::Parts(parts),
            }],
        },
    }
}

fn pdf_part() -> crate::model::ContentPart {
    crate::model::ContentPart::File {
        mime_type: "application/pdf".into(),
        filename: Some("report.pdf".into()),
        data: b"%PDF-1".to_vec(),
    }
}

/// Drains a provider stream so every event and the terminal result is produced.
async fn drain(mut stream: crate::provider::ProviderStream) {
    while let Some(event) = stream.next().await {
        event.unwrap();
    }
}

#[tokio::test]
async fn magpie_invocation_serializes_files_per_protocol() {
    let temp = tempfile::tempdir().unwrap();
    let responses = invocation_gateway(
        "/v1/responses",
        concat!(
            "data: {\"type\":\"response.output_text.delta\",\"delta\":\"done\"}\n\n",
            "data: {\"type\":\"response.completed\",\"response\":{}}\n\n",
        ),
    )
    .await;
    let responses_host =
        configured_invocation_host(&temp.path().join("responses"), responses.0).await;
    let mut file_invocation = invocation(&responses_host.1, vec![pdf_part()]);
    file_invocation.request.model.max_output_tokens = Some(8192);
    drain(
        responses_host
            .0
            .stream_model(file_invocation, CancellationToken::new(), None),
    )
    .await;
    let requests = responses.1.lock().await;
    assert_eq!(requests[0]["max_output_tokens"], 8192);
    assert_eq!(requests[0]["input"][0]["content"][0]["type"], "input_file");
    assert_eq!(
        requests[0]["input"][0]["content"][0]["filename"],
        "report.pdf"
    );
    assert_eq!(
        requests[0]["input"][0]["content"][0]["file_data"],
        "data:application/pdf;base64,JVBERi0x"
    );
    drop(requests);
    responses.4.abort();

    let chat = invocation_gateway("/v1/chat/completions", "data: [DONE]\n\n").await;
    let chat_host = configured_invocation_host(&temp.path().join("chat"), chat.0).await;
    drain(chat_host.0.stream_model(
        invocation(&chat_host.1, vec![pdf_part()]),
        CancellationToken::new(),
        None,
    ))
    .await;
    let requests = chat.1.lock().await;
    assert_eq!(requests[0]["messages"][0]["content"][0]["type"], "file");
    assert_eq!(
        requests[0]["messages"][0]["content"][0]["file"]["filename"],
        "report.pdf"
    );
    drop(requests);
    chat.4.abort();
}

#[tokio::test]
async fn magpie_invocation_propagates_cancellation() {
    let temp = tempfile::tempdir().unwrap();
    let messages = invocation_gateway("/v1/messages", "").await;
    let messages_host = configured_invocation_host(&temp.path().join("messages"), messages.0).await;
    let file = crate::model::ContentPart::File {
        mime_type: "text/plain".into(),
        filename: Some("notes.txt".into()),
        data: b"attachment text".to_vec(),
    };
    let cancellation = CancellationToken::new();
    let mut stream = messages_host.0.stream_model(
        invocation(&messages_host.1, vec![file]),
        cancellation.clone(),
        None,
    );
    assert!(matches!(
        stream.next().await,
        Some(Ok(ModelEvent::Start { .. }))
    ));
    tokio::time::timeout(Duration::from_secs(3), messages.2.notified())
        .await
        .expect("the invocation must reach the test gateway");
    let requests = messages.1.lock().await;
    assert_eq!(requests[0]["messages"][0]["content"][0]["type"], "document");
    assert_eq!(
        requests[0]["messages"][0]["content"][0]["source"]["type"],
        "plain_text"
    );
    assert_eq!(
        requests[0]["messages"][0]["content"][0]["source"]["data"],
        "attachment text"
    );
    assert_eq!(
        requests[0]["messages"][0]["content"][0]["title"],
        "notes.txt"
    );
    drop(requests);
    cancellation.cancel();
    tokio::time::timeout(Duration::from_secs(3), messages.3.notified())
        .await
        .expect("cancelling an invocation must close its upstream HTTP stream");
    messages.4.abort();
}

#[tokio::test]
async fn magpie_invocation_records_the_completed_call() {
    let temp = tempfile::tempdir().unwrap();
    let store = crate::calls::CallStore::at(temp.path().join("calls.db"));
    store
        .set_detailed_logging(crate::calls::PayloadStorage::Detailed)
        .await
        .unwrap();
    let responses = invocation_gateway(
        "/v1/responses",
        concat!(
            "data: {\"type\":\"response.output_text.delta\",\"delta\":\"done\"}\n\n",
            "data: {\"type\":\"response.completed\",\"response\":{}}\n\n",
        ),
    )
    .await;
    let host = configured_invocation_host(&temp.path().join("responses"), responses.0).await;
    let recorder = crate::calls::CallRecorder::start(
        store.clone(),
        crate::calls::NewLlmCall {
            call_id: "call".into(),
            run_id: "run".into(),
            conversation_id: "conversation".into(),
            provider_call_index: 0,
            model_hash: host.1.clone(),
            provider_type: "plugin".into(),
            provider_url: "plugin://dev.cursorbyoknext.plugins.magpie/magpie".into(),
            request_type: "plugin".into(),
            request_url: "plugin://dev.cursorbyoknext.plugins.magpie/magpie".into(),
            model_id: "model".into(),
            display_name: "Model".into(),
            reasoning_effort: None,
            fast: false,
            message_count: 1,
            tool_count: 0,
            detailed: true,
        },
    )
    .await;
    let mut stream = host.0.stream_model(
        invocation(&host.1, Vec::new()),
        CancellationToken::new(),
        Some(recorder.clone()),
    );
    while let Some(event) = stream.next().await {
        recorder.event(&event.unwrap()).await;
    }
    if !recorder.is_finished() {
        recorder
            .completed(crate::provider::FinishReason::Stop)
            .await;
    }
    let call = store.llm_call("call").await.unwrap().unwrap();
    assert_eq!(call.http_status, Some(200));
    assert!(call.response_bytes > 0);
    let request = store.llm_call_request("call").await.unwrap().unwrap();
    let mut transcript = request.headers.to_string();
    transcript.push_str(&request.body.to_string());
    assert!(!transcript.contains(FAKE_KEY));
    assert!(!transcript.contains("Bearer"));
    responses.4.abort();
}

#[tokio::test]
async fn magpie_invocation_records_cancellation() {
    let temp = tempfile::tempdir().unwrap();
    let store = crate::calls::CallStore::at(temp.path().join("calls.db"));
    let messages = invocation_gateway("/v1/messages", "").await;
    let host = configured_invocation_host(&temp.path().join("messages"), messages.0).await;
    let recorder = crate::calls::CallRecorder::start(
        store.clone(),
        crate::calls::NewLlmCall {
            call_id: "cancelled-call".into(),
            run_id: "run".into(),
            conversation_id: "conversation".into(),
            provider_call_index: 0,
            model_hash: host.1.clone(),
            provider_type: "plugin".into(),
            provider_url: "plugin://dev.cursorbyoknext.plugins.magpie/magpie".into(),
            request_type: "plugin".into(),
            request_url: "plugin://dev.cursorbyoknext.plugins.magpie/magpie".into(),
            model_id: "model".into(),
            display_name: "Model".into(),
            reasoning_effort: None,
            fast: false,
            message_count: 1,
            tool_count: 0,
            detailed: false,
        },
    )
    .await;
    let cancellation = CancellationToken::new();
    let mut stream = host.0.stream_model(
        invocation(&host.1, Vec::new()),
        cancellation.clone(),
        Some(recorder.clone()),
    );
    assert!(matches!(
        stream.next().await,
        Some(Ok(ModelEvent::Start { .. }))
    ));
    tokio::time::timeout(Duration::from_secs(3), messages.2.notified())
        .await
        .expect("the invocation must reach the test gateway");
    cancellation.cancel();
    while stream.next().await.is_some() {}
    recorder.cancelled().await;
    let call = store.llm_call("cancelled-call").await.unwrap().unwrap();
    assert_eq!(call.status, crate::calls::CallStatus::Cancelled);
    messages.4.abort();
}

#[tokio::test]
async fn magpie_invocation_marks_resource_invalid_on_http_401() {
    let temp = tempfile::tempdir().unwrap();
    let gateway =
        invocation_gateway_with_status("/v1/chat/completions", "unauthorized\n", 401).await;
    let host = configured_invocation_host(temp.path(), gateway.0).await;
    let mut stream = host.0.stream_model(
        invocation(&host.1, Vec::new()),
        CancellationToken::new(),
        None,
    );
    let mut error = None;
    while let Some(event) = stream.next().await {
        if let Err(failed) = event {
            error = Some(failed.to_string());
        }
    }
    assert!(
        error
            .as_deref()
            .is_some_and(|message| message.contains("HTTP 401")),
        "{error:?}"
    );
    let snapshot = host.0.snapshot().await;
    match &snapshot.plugins[0].resources[0].resources[0].state {
        crate::plugins::ResourceState::Invalid { message } => {
            assert_eq!(
                message.as_deref(),
                Some("Magpie authorization failed; check the API key")
            );
        }
        other => panic!("expected invalid resource, got {other:?}"),
    }
    gateway.4.abort();
}

fn invoke_frame_params(frame: &[u8]) -> serde_json::Value {
    let value: serde_json::Value = serde_json::from_slice(frame.trim_ascii()).unwrap();
    assert_eq!(value["method"], "provider.invoke");
    value["params"].clone()
}

fn assert_invoke_frame_has_no_body(params: &serde_json::Value) {
    assert!(params.get("request").is_none());
    assert!(params.get("messages").is_none());
    assert!(params.get("tools").is_none());
    assert!(params.get("instructions").is_none());
    let encoded = serde_json::to_string(params).unwrap();
    assert!(!encoded.contains("dataBase64"));
    assert!(!encoded.contains("attachment"));
    assert!(!encoded.contains("hello"));
}

#[tokio::test]
async fn magpie_invoke_frame_does_not_include_or_grow_with_the_model_body() {
    let temp = tempfile::tempdir().unwrap();
    let gateway = invocation_gateway(
        "/v1/responses",
        concat!(
            "data: {\"type\":\"response.output_text.delta\",\"delta\":\"done\"}\n\n",
            "data: {\"type\":\"response.completed\",\"response\":{}}\n\n",
        ),
    )
    .await;
    let host = configured_invocation_host(&temp.path().join("frames"), gateway.0).await;
    let mut short = host.0.stream_model(
        invocation(
            &host.1,
            vec![crate::model::ContentPart::Text {
                text: "hello".into(),
            }],
        ),
        CancellationToken::new(),
        None,
    );
    assert!(matches!(
        short.next().await,
        Some(Ok(ModelEvent::Start { .. }))
    ));
    let short_frame = host.0.last_invoke_frame(MAGPIE).await;
    let short_params = invoke_frame_params(&short_frame);
    assert_invoke_frame_has_no_body(&short_params);
    drop(short);

    let mut long_history = Vec::new();
    for index in 0..40 {
        long_history.push(crate::model::ProjectedMessage {
            message_id: format!("m{index:02}"),
            role: crate::model::Role::User,
            content: crate::model::ProjectedContent::Parts(vec![crate::model::ContentPart::Text {
                text: format!("turn-{index}-{}", "x".repeat(256)),
            }]),
        });
    }
    long_history.push(crate::model::ProjectedMessage {
        message_id: "file".into(),
        role: crate::model::Role::User,
        content: crate::model::ProjectedContent::Parts(vec![crate::model::ContentPart::File {
            mime_type: "application/pdf".into(),
            filename: Some("blob.pdf".into()),
            data: vec![0_u8; 1024 * 1024],
        }]),
    });
    let mut long_invocation = invocation(&host.1, Vec::new());
    long_invocation.request.history = long_history;
    let mut long = host
        .0
        .stream_model(long_invocation, CancellationToken::new(), None);
    assert!(matches!(
        long.next().await,
        Some(Ok(ModelEvent::Start { .. }))
    ));
    let long_frame = host.0.last_invoke_frame(MAGPIE).await;
    let long_params = invoke_frame_params(&long_frame);
    assert_invoke_frame_has_no_body(&long_params);
    assert_eq!(short_frame.len(), long_frame.len());
    assert_eq!(short_params, long_params);
    assert_eq!(host.0.sdk_projection_count(MAGPIE).await, 0);
    drop(long);
    gateway.4.abort();
}

#[tokio::test]
async fn binds_live_models_to_resource_ids() {
    // The binding happens inside the cache, so its effect is observed through
    // the same read the picker makes.
    let cache = super::super::catalog::cache::CatalogCache::default();
    let key = super::super::catalog::cache::LiveCatalogKey {
        plugin: "dev.cursorbyoknext.plugins.magpie".into(),
        provider: "magpie".into(),
        resource: "resource-1".into(),
    };
    let entry = cache
        .store(
            key,
            Ok(vec![StoredModel::for_test("gpt-5", "GPT")]),
            "resource-1",
        )
        .await;
    assert_eq!(entry.models[0].id(), "resource-1/gpt-5");
    assert_eq!(
        crate::plugins::parse_model_id(&format!(
            "plugin:dev.cursorbyoknext.plugins.magpie/magpie/{}",
            entry.models[0].id()
        )),
        Some(crate::plugins::ModelId {
            plugin: "dev.cursorbyoknext.plugins.magpie",
            provider: "magpie",
            model: "resource-1/gpt-5",
        })
    );
}
#[tokio::test]
async fn collector_failures_are_visible_as_safe_vm_failed_snapshots() {
    for source in [
        "throw new Error('secret private-source-path')",
        "await Promise.reject(new Error('secret private-source-path'))",
        "await import('./missing.js')",
    ] {
        let modules = super::super::vm::loader::Modules::in_memory([("sdk/collect.js", source)]);
        let root = tempfile::tempdir().unwrap();
        let host = PluginHost::new(
            PluginCatalog::with_collector_override(root.path(), modules),
            PluginDataStore::at(root.path().join("data")).unwrap(),
        );
        let snapshot = host.snapshot().await;
        assert!(!snapshot.runtime_ready);
        assert_eq!(
            snapshot.runtime_error,
            Some(super::super::text("plugin.error.vm_failed"))
        );
        assert_eq!(snapshot.plugins.len(), 1);
        assert!(!snapshot.plugins[0].runtime_ready);
        assert!(
            !serde_json::to_string(&snapshot)
                .unwrap()
                .contains("private-source-path")
        );
    }
}

fn write_sample_archive(dest: &std::path::Path, version: &str, label: &str) {
    use std::io::Write as _;
    let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"></svg>"#;
    let mut writer = zip::ZipWriter::new(std::fs::File::create(dest).unwrap());
    let opts = zip::write::SimpleFileOptions::default();
    writer.start_file("plugin.json", opts).unwrap();
    writer
        .write_all(
            serde_json::json!({
                "apiVersion": 1,
                "id": "dev.cursorbyoknext.plugins.sample",
                "name": "Sample",
                "version": version,
                "icon": "assets/icon.svg",
                "entry": "main.js",
                "permissions": { "network": [], "resourceOrigin": false }
            })
            .to_string()
            .as_bytes(),
        )
        .unwrap();
    writer.start_file("assets/icon.svg", opts).unwrap();
    writer.write_all(svg).unwrap();
    writer.start_file("ui/bundle.js", opts).unwrap();
    writer.write_all(b"export default function () {}").unwrap();
    writer.start_file("main.js", opts).unwrap();
    writer
        .write_all(
            format!(
                r#"import {{ defineProviderPlugin }} from "cursor-byok-next:plugin";
export default defineProviderPlugin({{
  providers: [{{
    id: "echo",
    displayName: "{label}",
    providerType: "echo",
    hasModels: false,
    async invoke(input, output) {{
      await input.readRequest();
      await output.emit({{ type: "text-delta", text: "{label}" }});
      return {{ status: "completed" }};
    }}
  }}]
}});"#
            )
            .as_bytes(),
        )
        .unwrap();
    writer.finish().unwrap();
}

#[tokio::test]
async fn install_update_and_uninstall_archive_through_plugin_host() {
    let temp = tempfile::tempdir().unwrap();
    let host = PluginHost::for_test(temp.path()).unwrap();
    let archive_v1 = temp.path().join("sample-v1.byokplugin");
    write_sample_archive(&archive_v1, "0.1.0", "Sample V1");
    let installed = host
        .install_package(&archive_v1, super::super::RestoreRetained::Discard, None)
        .await
        .unwrap();
    assert!(!installed.updated);
    assert_eq!(
        installed.origin,
        super::super::manifest::PluginOrigin::UserInstalled
    );

    let snap1 = host.snapshot().await;
    let sample1 = snap1
        .plugins
        .iter()
        .find(|plugin| plugin.id == "dev.cursorbyoknext.plugins.sample")
        .unwrap();
    assert_eq!(sample1.version, "0.1.0");
    assert!(sample1.runtime_ready);
    assert_eq!(
        sample1.origin,
        super::super::manifest::PluginOrigin::UserInstalled
    );
    assert!(!sample1.unverified);

    let archive_v2 = temp.path().join("sample-v2.byokplugin");
    write_sample_archive(&archive_v2, "0.2.0", "Sample V2");
    let updated = host
        .install_package(&archive_v2, super::super::RestoreRetained::Restore, None)
        .await
        .unwrap();
    assert!(updated.updated);

    let snap2 = host.snapshot().await;
    let sample2 = snap2
        .plugins
        .iter()
        .find(|plugin| plugin.id == "dev.cursorbyoknext.plugins.sample")
        .unwrap();
    assert_eq!(sample2.version, "0.2.0");
    assert_eq!(
        sample2.providers[0].display_name,
        serde_json::json!("Sample V2")
    );

    host.uninstall_plugin("dev.cursorbyoknext.plugins.sample", UninstallData::Remove)
        .await
        .unwrap();
    let snap3 = host.snapshot().await;
    assert!(
        snap3
            .plugins
            .iter()
            .all(|plugin| plugin.id != "dev.cursorbyoknext.plugins.sample")
    );
}

#[tokio::test]
async fn bundled_magpie_uninstall_tamper_and_explicit_update_flow() {
    let temp = tempfile::tempdir().unwrap();
    let host = PluginHost::for_test(temp.path()).unwrap();

    let snap = host.snapshot().await;
    let magpie = snap.plugins.iter().find(|p| p.id == MAGPIE).unwrap();
    assert_eq!(magpie.origin, super::super::manifest::PluginOrigin::Bundled);
    assert!(!magpie.unverified);
    assert!(magpie.bundled_update_version.is_none());

    // Add a gateway first so we verify an update/re-seed keeps or resets cleanly.
    let (origin, _offline, _calls, server) = fake_gateway().await;
    host.form_submit(
        MAGPIE,
        "gateway",
        "connect",
        serde_json::json!({ "base-url": origin, "api-key": FAKE_KEY }),
    )
    .await
    .unwrap();

    // Tamper with a package file: Magpie keeps loading & working, but origin downgrades to unverified user_installed.
    let catalog_js = temp
        .path()
        .join("plugins")
        .join(MAGPIE)
        .join("magpie/catalog.js");
    let original = std::fs::read_to_string(&catalog_js).unwrap();
    std::fs::write(&catalog_js, format!("{original}\n// user-edited")).unwrap();
    host.reset_plugin_runtime(MAGPIE).await;
    let tampered = host.snapshot().await;
    let magpie_tampered = tampered.plugins.iter().find(|p| p.id == MAGPIE).unwrap();
    assert!(magpie_tampered.runtime_ready);
    assert_eq!(
        magpie_tampered.origin,
        super::super::manifest::PluginOrigin::UserInstalled
    );
    assert!(magpie_tampered.unverified);

    // User confirms explicit bundled restore/update -> back to verified Bundled, data preserved.
    let restored = host.update_bundled_plugin(MAGPIE).await.unwrap();
    assert!(restored.updated);
    let snap_restored = host.snapshot().await;
    let magpie_restored = snap_restored
        .plugins
        .iter()
        .find(|p| p.id == MAGPIE)
        .unwrap();
    assert_eq!(
        magpie_restored.origin,
        super::super::manifest::PluginOrigin::Bundled
    );
    assert!(!magpie_restored.unverified);
    assert_eq!(magpie_restored.resources[0].resources.len(), 1);

    // Uninstall Magpie -> reload/rescan must NOT silently reinstall it.
    host.uninstall_plugin(MAGPIE, UninstallData::Remove)
        .await
        .unwrap();
    let snap_after_uninstall = host.snapshot().await;
    assert!(snap_after_uninstall.runtime_ready);
    assert!(snap_after_uninstall.plugins.is_empty());

    host.reset_plugin_runtime(MAGPIE).await;
    let snap_restarted = host.snapshot().await;
    assert!(snap_restarted.plugins.is_empty());
    server.abort();
}

fn write_action_test_archive(dest: &std::path::Path) {
    use std::io::Write as _;
    let mut writer = zip::ZipWriter::new(std::fs::File::create(dest).unwrap());
    let opts = zip::write::SimpleFileOptions::default();
    let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"></svg>"#;
    writer.start_file("plugin.json", opts).unwrap();
    writer
        .write_all(
            serde_json::json!({
                "apiVersion": 1,
                "id": "dev.example.actions",
                "name": "ActionPlugin",
                "version": "0.1.0",
                "icon": "assets/icon.svg",
                "entry": "main.js",
                "permissions": { "network": ["blocked.example.com"], "resourceOrigin": false },
                "ui": {
                    "entry": "ui/bundle.js",
                    "views": [{ "id": "main", "displayName": "Main" }],
                    "actions": [
                        {
                            "id": "sync-btn",
                            "placement": "action",
                            "displayName": { "en-US": "Sync", "zh-CN": "同步" },
                            "when": "runtimeReady",
                            "target": { "type": "command", "method": "sync.run" }
                        },
                        {
                            "id": "hidden-btn",
                            "placement": "action",
                            "displayName": "Hidden",
                            "when": "!runtimeReady",
                            "target": { "type": "command", "method": "sync.run" }
                        },
                        {
                            "id": "cfg-menu",
                            "placement": "menu",
                            "displayName": "ConfiguredOnly",
                            "when": "configured",
                            "target": { "type": "view", "view": "main" }
                        }
                    ]
                },
                "methods": [
                    { "id": "sync.run", "params": { "label": { "type": "string", "required": false } } },
                    { "id": "probe.net" }
                ]
            })
            .to_string()
            .as_bytes(),
        )
        .unwrap();
    writer.start_file("assets/icon.svg", opts).unwrap();
    writer.write_all(svg).unwrap();
    writer.start_file("ui/bundle.js", opts).unwrap();
    writer.write_all(b"export default function () {}").unwrap();
    writer.start_file("main.js", opts).unwrap();
    writer
        .write_all(
            r#"import { defineProviderPlugin } from "cursor-byok-next:plugin";
export default defineProviderPlugin({
  providers: [],
  methods: {
"sync.run": async (params) => ({
  secretLeak: "must-not-surface",
  notice: { level: "success", message: { "en-US": "Done " + (params.label ?? ""), "zh-CN": "完成" } }
}),
"probe.net": async (_params, context) => {
  await context.network.fetch("https://blocked.example.com/ping");
  return { notice: { level: "info", message: "ok" } };
}
  }
});"#
            .as_bytes(),
        )
        .unwrap();
    writer.finish().unwrap();
}

#[tokio::test]
async fn manifest_card_actions_when_command_methods_and_network_scope() {
    let temp = tempfile::tempdir().unwrap();
    let host = PluginHost::for_test(temp.path()).unwrap();
    let archive = temp.path().join("third-party-actions.byokplugin");
    write_action_test_archive(&archive);

    let preview = host.preview_package(&archive).await.unwrap();
    assert!(!preview.is_update);
    assert_eq!(preview.fingerprint.methods.len(), 2);

    host.install_package(
        &archive,
        super::super::RestoreRetained::Discard,
        Some(preview.archive_sha256),
    )
    .await
    .unwrap();
    let snap = host.snapshot().await;
    let plugin = snap
        .plugins
        .iter()
        .find(|item| item.id == "dev.example.actions")
        .unwrap();
    assert_eq!(plugin.views.len(), 1);
    assert_eq!(plugin.actions.len(), 3);
    assert!(plugin.actions[0].visible && plugin.actions[0].enabled);
    assert!(!plugin.actions[1].visible && !plugin.actions[1].enabled);
    assert!(plugin.actions[2].visible && !plugin.actions[2].enabled);

    let result = host
        .invoke_command(
            "dev.example.actions",
            "sync.run",
            serde_json::json!({ "label": "ok" }),
        )
        .await
        .unwrap();
    let notice = result.notice.unwrap();
    assert_eq!(notice.level, super::super::descriptor::NoticeLevel::Success);
    assert_eq!(notice.message["en-US"], "Done ok");

    assert!(
        host.invoke_command("dev.example.actions", "unknown.cmd", serde_json::json!({}))
            .await
            .is_err()
    );
    assert!(
        host.invoke_command(
            "dev.example.actions",
            "sync.run",
            serde_json::json!({ "unknownParam": 1 })
        )
        .await
        .is_err()
    );
    assert!(
        host.invoke_command("dev.example.actions", "probe.net", serde_json::json!({}))
            .await
            .is_err()
    );
}

async fn poll_view_until<F>(
    registry: &PluginViewRegistry,
    session_id: &str,
    mut predicate: F,
) -> serde_json::Value
where
    F: FnMut(&serde_json::Value) -> bool,
{
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let frames = registry.poll_session(session_id).await;
            assert!(
                !frames.is_empty(),
                "plugin view session closed before expected frame"
            );
            for raw in frames {
                let parsed: serde_json::Value = serde_json::from_str(&raw).expect("valid UI JSON");
                if predicate(&parsed) {
                    return parsed;
                }
            }
        }
    })
    .await
    .expect("plugin view frame timeout")
}

fn gateway_business_script(origin: &str) -> String {
    format!(
        r#"
        const bridge = globalThis.__byokViewHost;
        const events = [];
        bridge.onHostMessage(raw => {{
          const msg = JSON.parse(raw);
          if (msg.type === "plugin.event") events.push(msg);
        }});
        (async () => {{
          await bridge.callHost("plugin.sub", JSON.stringify({{ events: ["resources.changed"] }}));
          const initial = JSON.parse(await bridge.callHost("plugin.business", JSON.stringify({{ operation: "snapshot" }})));
          const denied = await bridge.callHost("plugin.business", JSON.stringify({{ operation: "install" }})).then(() => null, e => String(e?.message ?? e));
          const submitted = JSON.parse(await bridge.callHost("plugin.business", JSON.stringify({{
            operation: "submit",
            params: {{ resourceType: "gateway", methodId: "connect", values: {{ "base-url": "{origin}/ignored", "api-key": "{FAKE_KEY}" }} }},
          }})));
          const refreshed = JSON.parse(await bridge.callHost("plugin.business", JSON.stringify({{
            operation: "refresh",
            params: {{ providerId: "magpie" }},
          }})));
          const removed = JSON.parse(await bridge.callHost("plugin.business", JSON.stringify({{
            operation: "remove",
            params: {{ resourceType: "gateway", resourceId: submitted.snapshot.resources[0].resources[0].id }},
          }})));
          await new Promise(resolve => setTimeout(resolve, 40));
          bridge.sendUi(JSON.stringify({{
            type: "ui.render",
            version: 1,
            viewId: "gateways",
            rev: 1,
            tree: {{ type: "Text", children: [JSON.stringify({{ initial, denied, submitted, refreshed, removed, events }})] }},
          }}));
        }})();
        "#
    )
}

fn assert_gateway_business_report(
    report: &serde_json::Value,
    origin: &str,
    render: &serde_json::Value,
) {
    assert_eq!(
        report["initial"]["snapshot"]["resources"][0]["resources"],
        serde_json::json!([])
    );
    assert!(
        report["denied"]
            .as_str()
            .is_some_and(|m| m.contains("denied")),
        "unknown operations are denied: {report}"
    );
    let submitted = &report["submitted"];
    assert_eq!(submitted["ok"], true);
    assert_eq!(
        submitted["snapshot"]["resources"][0]["resources"][0]["displayName"],
        origin
    );
    // The View reads `state.status`; a flattened `status` on the resource made
    // every ready gateway render as invalid.
    assert_eq!(
        submitted["snapshot"]["resources"][0]["resources"][0]["state"],
        serde_json::json!({ "status": "ready" })
    );
    assert!(submitted["seq"].as_u64().unwrap() > report["initial"]["seq"].as_u64().unwrap());
    assert_eq!(
        report["refreshed"]["snapshot"]["providers"][0]["models"][0]["displayName"],
        "GPT-5"
    );
    assert_eq!(
        report["removed"]["snapshot"]["resources"][0]["resources"],
        serde_json::json!([])
    );
    let events = report["events"].as_array().unwrap();
    assert_eq!(
        events.len(),
        3,
        "submit, refresh and remove each emit: {report}"
    );
    assert!(events.iter().all(
        |event| event["event"] == "resources.changed" && !event.to_string().contains(FAKE_KEY)
    ));
    assert!(!render.to_string().contains(FAKE_KEY));
}

#[tokio::test]
async fn magpie_bundled_ui_view_drives_gateway_business_through_view_bridge() {
    let temp = tempfile::tempdir().unwrap();
    let host = PluginHost::for_test(temp.path()).unwrap();
    let (origin, _offline, _calls, server) = fake_gateway().await;
    let snap = host.snapshot().await;
    let magpie = snap
        .plugins
        .iter()
        .find(|item| item.id == MAGPIE)
        .expect("bundled magpie loads");
    assert_eq!(magpie.views.len(), 1);
    assert_eq!(magpie.views[0].id, "gateways");
    assert_eq!(magpie.actions.len(), 1);
    assert_eq!(
        magpie.actions[0].target,
        super::super::manifest::ActionTarget::View {
            view: "gateways".into()
        }
    );

    let registry = host.view_registry();
    let manifest = Arc::new(
        host.find_entry(MAGPIE)
            .await
            .expect("magpie entry")
            .manifest
            .clone(),
    );
    let guard = registry
        .open_session_guard(manifest, "gateways", gateway_business_script(&origin))
        .unwrap();

    let render = poll_view_until(&registry, guard.session_id(), |v| v["type"] == "ui.render").await;
    let report: serde_json::Value =
        serde_json::from_str(render["tree"]["children"][0].as_str().unwrap()).unwrap();
    assert_gateway_business_report(&report, &origin, &render);
    server.abort();
}

#[tokio::test]
async fn magpie_bundled_release_ui_renders_gateway_view_under_declarative_vm() {
    let temp = tempfile::tempdir().unwrap();
    let host = PluginHost::for_test(temp.path()).unwrap();
    let snap = host.snapshot().await;
    let magpie = snap
        .plugins
        .iter()
        .find(|item| item.id == MAGPIE)
        .expect("bundled magpie loads");
    assert_eq!(magpie.views.len(), 1);
    assert_eq!(magpie.views[0].id, "gateways");
    assert_eq!(magpie.actions.len(), 1);
    assert_eq!(
        magpie.actions[0].target,
        super::super::manifest::ActionTarget::View {
            view: "gateways".into()
        }
    );

    let session_id = host
        .open_view(MAGPIE, "gateways", "light", "zh-CN")
        .await
        .unwrap();
    let loading = poll_view_until(&host.view_registry(), &session_id, |v| {
        v["type"] == "ui.render"
    })
    .await;
    assert_eq!(loading["viewId"], "gateways");
    assert_eq!(loading["rev"], 1);
    assert_eq!(loading["tree"]["type"], "Stack");
    let initial = loading.to_string();
    assert!(initial.contains("Magpie 网关"), "Chinese copy: {initial}");
    assert!(
        initial.contains("正在读取插件状态"),
        "loading state before the snapshot arrives: {initial}"
    );
    assert!(
        !initial.contains("工作区备注"),
        "notes view is gone: {initial}"
    );

    let loaded = tokio::time::timeout(Duration::from_secs(5), async {
        let mut seen = initial.clone();
        loop {
            let frames = host.view_registry().poll_session(&session_id).await;
            assert!(
                !frames.is_empty(),
                "view session closed before the loaded state arrived: {seen}"
            );
            for raw in frames {
                seen.push_str(&raw);
                if seen.contains("添加上游网关") && seen.contains("模型目录") {
                    return seen;
                }
            }
        }
    })
    .await
    .expect("gateway form did not appear after the snapshot arrived");
    assert!(loaded.contains("还没有网关"), "empty list: {loaded}");
    assert!(loaded.contains("模型目录"), "catalog section: {loaded}");
    assert!(!loaded.contains("工作区备注"));

    host.close_view(&session_id);
}

#[tokio::test]
async fn magpie_bundled_release_ui_offers_removal_without_a_revoke_hook() {
    let temp = tempfile::tempdir().unwrap();
    let host = PluginHost::for_test(temp.path()).unwrap();
    let (origin, _requested, server) = status_gateway("500 Internal Server Error").await;
    host.form_submit(
        MAGPIE,
        "gateway",
        "connect",
        serde_json::json!({ "base-url": origin, "api-key": FAKE_KEY }),
    )
    .await
    .unwrap();

    let snapshot = host.business_snapshot(MAGPIE).await;
    assert!(
        !snapshot.resources[0].can_remove,
        "Magpie has no upstream revoke hook; removal is local"
    );

    let session_id = host
        .open_view(MAGPIE, "gateways", "light", "zh-CN")
        .await
        .unwrap();
    let loaded = tokio::time::timeout(Duration::from_secs(5), async {
        let mut seen = String::new();
        loop {
            let frames = host.view_registry().poll_session(&session_id).await;
            assert!(
                !frames.is_empty(),
                "view session closed before the gateway row arrived: {seen}"
            );
            for raw in frames {
                seen.push_str(&raw);
                if seen.contains("已连接网关") && seen.contains("移除") {
                    return seen;
                }
            }
        }
    })
    .await
    .expect("the connected gateway row did not render its removal button");
    assert!(
        loaded.contains("http://127.0.0.1"),
        "the stored gateway is listed: {loaded}"
    );

    host.close_view(&session_id);
    server.abort();
}

const NOTES_VIEW_MANIFEST: &[u8] = br#"{
  "apiVersion": 1,
  "id": "dev.example.notes",
  "name": "Notes View",
  "version": "1.0.0",
  "icon": "assets/icon.svg",
  "entry": "main.js",
  "ui": {
    "entry": "ui/bundle.js",
    "assetsDir": "ui/assets",
    "views": [{ "id": "workspace", "displayName": "Workspace" }],
    "actions": [{ "id": "open", "placement": "action", "displayName": "Open", "target": { "type": "view", "view": "workspace" } }]
  },
  "methods": [
    { "id": "fs.roundtrip", "params": { "note": { "type": "string", "required": true } } },
    { "id": "fs.check", "params": {} }
  ],
  "permissions": { "network": ["docs.example.com"], "resourceOrigin": false }
}"#;

const NOTES_VIEW_UI_BUNDLE: &[u8] = br#"
const bridge = globalThis.__byokViewHost;
const events = [];
bridge.onHostMessage(raw => {
  const msg = JSON.parse(raw);
  if (msg.type === "plugin.event") events.push(msg);
});
(async () => {
  await bridge.callHost("plugin.sub", JSON.stringify({ events: ["memo.updated"] }));
  const check = JSON.parse(await bridge.callHost("plugin.call", JSON.stringify({ method: "fs.check", params: {} })));
  let res = null;
  if (!check.result.exists) {
    res = JSON.parse(await bridge.callHost("plugin.call", JSON.stringify({ method: "fs.roundtrip", params: { note: "retained-hello" } })));
    await new Promise(resolve => setTimeout(resolve, 40));
  }
  bridge.sendUi(JSON.stringify({
    type: "ui.render",
    version: 1,
    viewId: "workspace",
    rev: 1,
    tree: {
      type: "Text",
      children: [JSON.stringify({ check: check.result, res, events })],
    },
  }));
})();
"#;

const NOTES_VIEW_BACKEND_JS: &[u8] = br#"
import { defineProviderPlugin } from "cursor-byok-next:plugin";
export default defineProviderPlugin({
  providers: [],
  resources: [],
  methods: {
    "fs.roundtrip": async (params, ctx) => {
      await ctx.fs.writeText("state/memo.txt", String(params.note ?? ""));
      let readonlyDenied = false;
      try {
        await ctx.fs.writeText("ui/assets/banner.svg", "tamper");
      } catch (e) {
        readonlyDenied = String(e?.message ?? e).includes("read-only");
      }
      let traversalDenied = false;
      try {
        await ctx.fs.readText("../escape.txt");
      } catch (_) {
        traversalDenied = true;
      }
      await ctx.view.emit("memo.updated", { note: params.note });
      return {
        saved: await ctx.fs.readText("state/memo.txt"),
        readonlyDenied,
        traversalDenied,
      };
    },
    "fs.check": async (_params, ctx) => ({
      exists: await ctx.fs.exists("state/memo.txt"),
      saved: (await ctx.fs.exists("state/memo.txt")) ? await ctx.fs.readText("state/memo.txt") : null,
    }),
  },
});
"#;

fn write_notes_view_archive(archive: &std::path::Path) {
    use std::io::Write as _;
    let opts =
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    let mut writer = zip::ZipWriter::new(std::fs::File::create(archive).unwrap());
    let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1 1"/>"#;
    for (name, bytes) in [
        ("plugin.json", NOTES_VIEW_MANIFEST),
        ("assets/icon.svg", svg.as_slice()),
        ("ui/assets/banner.svg", svg.as_slice()),
        ("ui/bundle.js", NOTES_VIEW_UI_BUNDLE),
        ("main.js", NOTES_VIEW_BACKEND_JS),
    ] {
        writer.start_file(name, opts).unwrap();
        writer.write_all(bytes).unwrap();
    }
    writer.finish().unwrap();
}

#[tokio::test]
async fn third_party_ui_view_assets_fs_isolation_and_retained_reinstall() {
    let temp = tempfile::tempdir().unwrap();
    let host = PluginHost::for_test(temp.path()).unwrap();
    let archive = temp.path().join("workspace-view.byokplugin");
    write_notes_view_archive(&archive);

    let first_preview = host.preview_package(&archive).await.unwrap();
    assert!(!first_preview.is_update);
    assert!(!first_preview.has_retained_data);

    host.install_package(
        &archive,
        super::super::RestoreRetained::Discard,
        Some(first_preview.archive_sha256.clone()),
    )
    .await
    .unwrap();
    let session1 = host
        .open_view("dev.example.notes", "workspace", "light", "en-US")
        .await
        .unwrap();
    let first_frame = poll_view_until(&host.view_registry(), &session1, |v| {
        v["type"] == "ui.render"
    })
    .await;
    let first_report: serde_json::Value =
        serde_json::from_str(first_frame["tree"]["children"][0].as_str().unwrap()).unwrap();
    assert_eq!(first_report["res"]["result"]["saved"], "retained-hello");
    assert_eq!(first_report["res"]["result"]["readonlyDenied"], true);
    assert_eq!(first_report["res"]["result"]["traversalDenied"], true);
    assert_eq!(first_report["events"][0]["event"], "memo.updated");
    host.close_view(&session1);

    host.uninstall_plugin("dev.example.notes", UninstallData::Keep)
        .await
        .unwrap();
    let second_preview = host.preview_package(&archive).await.unwrap();
    assert!(!second_preview.is_update);
    assert!(second_preview.has_retained_data);

    host.install_package(&archive, super::super::RestoreRetained::Restore, None)
        .await
        .unwrap();
    let session2 = host
        .open_view("dev.example.notes", "workspace", "light", "en-US")
        .await
        .unwrap();
    let second_frame = poll_view_until(&host.view_registry(), &session2, |v| {
        v["type"] == "ui.render"
    })
    .await;
    let second_report: serde_json::Value =
        serde_json::from_str(second_frame["tree"]["children"][0].as_str().unwrap()).unwrap();
    assert_eq!(second_report["check"]["exists"], true);
    assert_eq!(second_report["check"]["saved"], "retained-hello");
    host.close_view(&session2);
}
