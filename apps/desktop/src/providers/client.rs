//! HTTP client, endpoint resolution, and streaming execution for custom providers.

use std::{
    collections::HashMap,
    sync::{Arc, OnceLock},
    time::Duration,
};

use serde_json::Value;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use url::Url;

use crate::{
    Error, Result,
    calls::{CallRecorder, is_sensitive_header},
    model::ModelInvocation,
    provider::{ModelEvent, ProviderStream},
};

use super::{
    adapters::{
        self, ProtocolKind,
        system_one::{DecisionRequest, DecisionResponse},
    },
    store::ResolvedCallTarget,
};

const HTTP_CONNECT_TIMEOUT: Duration = Duration::from_secs(30);
const HTTP_POOL_IDLE_TIMEOUT: Duration = Duration::from_secs(90);
const STREAM_EVENT_BUFFER: usize = 4096;
const DECISION_REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_DECISION_BODY_BYTES: usize = 2 * 1024 * 1024;
const MAX_DECISION_ERROR_BYTES: usize = 64 * 1024;
/// A probe that has no connection by then says so, as Magpie's
/// `connectWait` does: a dead host costs one wait, not one per probe.
const PROBE_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

/// Whether a client talks through the environment's proxy or straight at the host.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Route {
    Proxied,
    Direct,
}

#[derive(Default)]
pub(super) struct HttpClients {
    env: OnceLock<reqwest::Client>,
    direct: OnceLock<reqwest::Client>,
    probe_env: OnceLock<reqwest::Client>,
    probe_direct: OnceLock<reqwest::Client>,
}

impl HttpClients {
    pub(super) fn client_for(&self, url: &Url) -> Result<reqwest::Client> {
        let (cell, route) = if is_loopback_host(url) {
            (&self.direct, Route::Direct)
        } else {
            (&self.env, Route::Proxied)
        };
        Self::build(cell, route, HTTP_CONNECT_TIMEOUT)
    }

    /// The client protocol detection probes with: the same proxy policy as
    /// `client_for`, but a probe's own, shorter connection bound.
    pub(super) fn probe_client_for(&self, url: &Url) -> Result<reqwest::Client> {
        let (cell, route) = if is_loopback_host(url) {
            (&self.probe_direct, Route::Direct)
        } else {
            (&self.probe_env, Route::Proxied)
        };
        Self::build(cell, route, PROBE_CONNECT_TIMEOUT)
    }

    fn build(
        cell: &OnceLock<reqwest::Client>,
        route: Route,
        connect: Duration,
    ) -> Result<reqwest::Client> {
        if let Some(client) = cell.get() {
            return Ok(client.clone());
        }
        let mut builder = reqwest::Client::builder()
            .connect_timeout(connect)
            .pool_idle_timeout(HTTP_POOL_IDLE_TIMEOUT)
            .redirect(reqwest::redirect::Policy::none());
        if route == Route::Direct {
            builder = builder.no_proxy();
        }
        let built = builder
            .build()
            .map_err(|error| Error::context("failed to build HTTP client".into(), error))?;
        Ok(cell.get_or_init(|| built).clone())
    }
}

fn is_loopback_host(url: &Url) -> bool {
    match url.host() {
        Some(url::Host::Domain(domain)) => domain.eq_ignore_ascii_case("localhost"),
        Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
        Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
        None => false,
    }
}

pub(crate) fn auth_headers(protocol: ProtocolKind, secret: &str) -> HashMap<String, String> {
    match protocol {
        ProtocolKind::OpenAiChat | ProtocolKind::OpenAiResponses | ProtocolKind::SystemOne => {
            HashMap::from([("authorization".into(), format!("Bearer {secret}"))])
        }
        ProtocolKind::Anthropic => HashMap::from([("x-api-key".into(), secret.to_owned())]),
    }
}

pub(crate) fn resolve_endpoint(base_url: &str, protocol: ProtocolKind) -> Result<String> {
    let trimmed = base_url.trim().trim_end_matches('/');
    let parsed = Url::parse(trimmed)
        .map_err(|error| Error::Config(format!("invalid provider base URL: {error}")))?;
    if protocol == ProtocolKind::SystemOne
        && (trimmed.ends_with("/systemone") || trimmed.ends_with("/decisions"))
    {
        return Ok(trimmed.to_owned());
    }
    let suffix = match protocol {
        ProtocolKind::OpenAiChat => "/chat/completions",
        ProtocolKind::OpenAiResponses => "/responses",
        ProtocolKind::Anthropic => "/messages",
        ProtocolKind::SystemOne => "/systemone",
    };
    if trimmed.ends_with(suffix) {
        return Ok(trimmed.to_owned());
    }
    let path = parsed.path().trim_end_matches('/');
    if path.is_empty() {
        Ok(format!("{trimmed}/v1{suffix}"))
    } else {
        Ok(format!("{trimmed}{suffix}"))
    }
}

pub(crate) fn resolve_models_url(base_url: &str) -> Result<String> {
    let trimmed = base_url.trim().trim_end_matches('/');
    let _parsed = Url::parse(trimmed)
        .map_err(|error| Error::Config(format!("invalid provider base URL: {error}")))?;
    if trimmed.ends_with("/models") {
        return Ok(trimmed.to_owned());
    }
    for suffix in [
        "/chat/completions",
        "/responses",
        "/messages",
        "/systemone",
        "/decisions",
    ] {
        if let Some(prefix) = trimmed.strip_suffix(suffix) {
            return Ok(format!("{prefix}/models"));
        }
    }
    let parsed = Url::parse(trimmed)
        .map_err(|error| Error::Config(format!("invalid provider base URL: {error}")))?;
    let path = parsed.path().trim_end_matches('/');
    if path.is_empty() {
        Ok(format!("{trimmed}/v1/models"))
    } else {
        Ok(format!("{trimmed}/models"))
    }
}

pub(super) fn stream_target(
    http: Arc<HttpClients>,
    target: Result<ResolvedCallTarget>,
    mut invocation: ModelInvocation,
    cancellation: CancellationToken,
    recorder: Option<CallRecorder>,
) -> ProviderStream {
    Box::pin(async_stream::try_stream! {
        let target = target?;
        let endpoint = resolve_endpoint(&target.base_url, target.protocol)?;
        let url = Url::parse(&endpoint)
            .map_err(|error| Error::Config(format!("invalid provider endpoint URL: {error}")))?;
        let client = http.client_for(&url)?;
        if invocation.request.model.max_output_tokens.is_none() {
            invocation.request.model.max_output_tokens = target.max_output_tokens;
        }
        if invocation.request.model.context_window_tokens.is_none() {
            invocation.request.model.context_window_tokens = target.context_window;
        }
        if let Some(prompt) = target.system_prompt.as_deref() {
            let prompt = prompt.trim();
            let instructions = invocation.request.prompt.instructions.trim();
            invocation.request.prompt.instructions = if instructions.is_empty() {
                prompt.to_owned()
            } else if prompt.is_empty() {
                instructions.to_owned()
            } else {
                format!("{prompt}\n\n{instructions}")
            };
        }
        let mut headers = auth_headers(target.protocol, &target.secret);
        for header in &target.headers {
            headers.insert(header.name.clone(), header.value.clone());
        }
        let prepared = adapters::prepare_stream_request(
            target.protocol,
            &target.upstream_model_id,
            &invocation,
            headers,
            target.call_id_policy,
        )?;
        let mut request = client.post(url);
        let mut redacted_headers = serde_json::Map::new();
        for (name, value) in &prepared.headers {
            request = request.header(name, value);
            if !is_sensitive_header(name) {
                redacted_headers.insert(name.clone(), Value::String(value.clone()));
            }
        }
        if let Some(recorder) = &recorder {
            let body_json: Value = serde_json::from_str(&prepared.body_text)
                .unwrap_or_else(|_| Value::String(prepared.body_text.clone()));
            recorder.request(Value::Object(redacted_headers), &body_json).await;
        }
        let builder = request.body(prepared.body_text);
        yield ModelEvent::Start {
            model_call_id: invocation.call_id.clone(),
        };
        let (sender, mut receiver) = mpsc::channel::<Result<ModelEvent>>(STREAM_EVENT_BUFFER);
        let task_recorder = recorder.clone();
        let task_cancel = cancellation.clone();
        let handle = tokio::spawn(async move {
            let result = adapters::execute_stream(
                target.protocol,
                prepared.tool_names,
                builder,
                &task_cancel,
                task_recorder.as_ref(),
                |event| {
                    let _ = sender.try_send(Ok(event));
                },
            )
            .await;
            if let Err(error) = result {
                let _ = sender.send(Err(error)).await;
            }
        });
        while let Some(item) = receiver.recv().await {
            yield item?;
        }
        let _ = handle.await;
    })
}

pub(super) async fn decide_target(
    http: Arc<HttpClients>,
    target: Result<ResolvedCallTarget>,
    mut request: DecisionRequest,
    cancellation: CancellationToken,
    recorder: Option<CallRecorder>,
) -> Result<DecisionResponse> {
    let target = target?;
    if target.protocol != ProtocolKind::SystemOne {
        return Err(Error::Config(format!(
            "model '{}' is not configured for System One protocol",
            target.upstream_model_id
        )));
    }
    let endpoint = resolve_endpoint(&target.base_url, target.protocol)?;
    let url = Url::parse(&endpoint)
        .map_err(|error| Error::Config(format!("invalid provider endpoint URL: {error}")))?;
    let client = http.client_for(&url)?;
    if let Some(prompt) = target.system_prompt.as_deref() {
        adapters::system_one::prepend_instructions(&mut request, prompt);
    }
    let body = adapters::system_one::build_body(&target.upstream_model_id, &request);
    let body_text = serde_json::to_string(&body)?;

    let mut headers = HashMap::from([
        ("accept".into(), "application/json".into()),
        ("content-type".into(), "application/json".into()),
    ]);
    for (name, value) in auth_headers(target.protocol, &target.secret) {
        headers.insert(name, value);
    }
    for header in &target.headers {
        headers.insert(header.name.clone(), header.value.clone());
    }

    let mut builder = client.post(url);
    let mut redacted_headers = serde_json::Map::new();
    for (name, value) in &headers {
        builder = builder.header(name, value);
        if !is_sensitive_header(name) {
            redacted_headers.insert(name.clone(), Value::String(value.clone()));
        }
    }
    if let Some(recorder) = &recorder {
        recorder
            .request(Value::Object(redacted_headers), &body)
            .await;
    }

    let mut response = tokio::select! {
        () = cancellation.cancelled() => return Err(Error::Cancelled),
        () = tokio::time::sleep(DECISION_REQUEST_TIMEOUT) => {
            return Err(Error::Provider(format!(
                "System One request timed out after {} seconds",
                DECISION_REQUEST_TIMEOUT.as_secs()
            )));
        }
        response = builder.body(body_text).send() => {
            response.map_err(|error| Error::Provider(format!("System One network request failed: {error}")))?
        }
    };
    let status = response.status().as_u16();
    if let Some(recorder) = &recorder {
        recorder.response_headers(status).await;
    }
    let bytes = read_decision_bytes(&mut response, &cancellation, recorder.as_ref()).await?;
    if !(200..300).contains(&status) {
        let end = bytes.len().min(MAX_DECISION_ERROR_BYTES);
        return Err(Error::HttpStatus {
            status,
            body: String::from_utf8_lossy(&bytes[..end]).into_owned(),
        });
    }
    let parsed = adapters::system_one::parse_response(&bytes)?;
    if let Some(usage) = parsed.usage
        && let Some(recorder) = &recorder
    {
        recorder.usage(usage).await;
    }
    Ok(parsed)
}

async fn read_decision_bytes(
    response: &mut reqwest::Response,
    cancellation: &CancellationToken,
    recorder: Option<&CallRecorder>,
) -> Result<Vec<u8>> {
    let mut body = Vec::new();
    loop {
        let chunk = tokio::select! {
            () = cancellation.cancelled() => return Err(Error::Cancelled),
            () = tokio::time::sleep(DECISION_REQUEST_TIMEOUT) => {
                return Err(Error::Provider("System One response timed out".into()));
            }
            chunk = response.chunk() => {
                chunk.map_err(|error| Error::Provider(format!("cannot read System One response: {error}")))?
            }
        };
        let Some(chunk) = chunk else { break };
        if body.len().saturating_add(chunk.len()) > MAX_DECISION_BODY_BYTES {
            return Err(Error::Provider(
                "System One response body exceeds 2 MiB limit".into(),
            ));
        }
        if let Some(recorder) = recorder {
            recorder.response_chunk(&chunk).await;
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        model::{
            ContentPart, ModelInvocation, ModelRequest, ModelSpec, NativeWebSearch,
            ProjectedContent, ProjectedMessage, PromptSpec, Role,
        },
        providers::{
            AddModelInput, ModelHeader, ProviderStore, adapters::ProtocolKind,
            store::custom_model_id,
        },
    };
    use futures_util::StreamExt;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[test]
    fn resolves_protocol_endpoints_and_models_urls() {
        assert_eq!(
            resolve_endpoint("https://api.openai.com", ProtocolKind::OpenAiChat).unwrap(),
            "https://api.openai.com/v1/chat/completions"
        );
        assert_eq!(
            resolve_endpoint("https://api.openai.com/v1", ProtocolKind::OpenAiResponses).unwrap(),
            "https://api.openai.com/v1/responses"
        );
        assert_eq!(
            resolve_endpoint("https://gateway.example/proxy", ProtocolKind::Anthropic).unwrap(),
            "https://gateway.example/proxy/messages"
        );
        assert_eq!(
            resolve_endpoint(
                "https://gateway.example/custom/chat/completions",
                ProtocolKind::OpenAiChat
            )
            .unwrap(),
            "https://gateway.example/custom/chat/completions"
        );
        assert_eq!(
            resolve_models_url("https://api.openai.com").unwrap(),
            "https://api.openai.com/v1/models"
        );
        assert_eq!(
            resolve_models_url("https://api.openai.com/v1").unwrap(),
            "https://api.openai.com/v1/models"
        );
        assert_eq!(
            resolve_models_url("https://api.anthropic.com/v1/messages").unwrap(),
            "https://api.anthropic.com/v1/models"
        );
        assert_eq!(
            resolve_endpoint("https://openrouter.ai/api/v1", ProtocolKind::SystemOne).unwrap(),
            "https://openrouter.ai/api/v1/systemone"
        );
        assert_eq!(
            resolve_endpoint(
                "https://openrouter.ai/api/alpha/decisions",
                ProtocolKind::SystemOne
            )
            .unwrap(),
            "https://openrouter.ai/api/alpha/decisions"
        );
        assert_eq!(
            resolve_endpoint("https://api.typesafe.ai", ProtocolKind::SystemOne).unwrap(),
            "https://api.typesafe.ai/v1/systemone"
        );
        assert_eq!(
            resolve_models_url("https://openrouter.ai/api/v1/systemone").unwrap(),
            "https://openrouter.ai/api/v1/models"
        );
        assert_eq!(
            resolve_models_url("https://openrouter.ai/api/alpha/decisions").unwrap(),
            "https://openrouter.ai/api/alpha/models"
        );
    }

    async fn mock_sse_server(
        expected_path: &'static str,
        response_body: &'static str,
    ) -> (String, tokio::sync::oneshot::Receiver<(String, String)>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (tx, rx) = tokio::sync::oneshot::channel();
        tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut buf = vec![0_u8; 8192];
            let read = socket.read(&mut buf).await.unwrap();
            let req = String::from_utf8_lossy(&buf[..read]).into_owned();
            let first_line = req.lines().next().unwrap_or_default().to_owned();
            assert!(
                first_line.contains(expected_path),
                "unexpected path in {first_line}"
            );
            let _ = tx.send((first_line, req));
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                response_body.len(),
                response_body
            );
            socket.write_all(resp.as_bytes()).await.unwrap();
        });
        (format!("http://{addr}"), rx)
    }

    fn sample_invocation(full_model_id: &str) -> ModelInvocation {
        ModelInvocation {
            call_id: "call-1".into(),
            run_id: "run-1".into(),
            conversation_id: "conv-1".into(),
            provider_call_index: 0,
            request: ModelRequest {
                prompt: PromptSpec {
                    instructions: "Be concise".into(),
                    tools: Vec::new(),
                    web_search: NativeWebSearch::Disabled,
                },
                model: ModelSpec::new(full_model_id),
                history: vec![ProjectedMessage {
                    message_id: "m1".into(),
                    role: Role::User,
                    content: ProjectedContent::Parts(vec![ContentPart::Text { text: "hi".into() }]),
                }],
            },
        }
    }

    #[tokio::test]
    async fn streams_custom_provider_with_per_model_protocol_override() {
        let dir = tempfile::tempdir().unwrap();
        let store = ProviderStore::at(dir.path().join("providers.json")).unwrap();
        let sse = "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"usage\":{\"input_tokens\":5}}}\n\n\
                   event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n\
                   event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"hello\"}}\n\n\
                   event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":0}\n\n\
                   event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":2}}\n\n\
                   event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n";
        let (origin, req_rx) = mock_sse_server("/v1/messages", sse).await;
        let (pid, _) = store
            .create_provider(
                "mixed",
                &origin,
                ProtocolKind::OpenAiChat,
                Some("k1"),
                Some("sk-custom-secret-1234"),
            )
            .unwrap();
        store
            .add_models(
                &pid,
                vec![AddModelInput {
                    id: "claude-sonnet-4-5".into(),
                    display_name: "Sonnet".into(),
                    protocol: Some(ProtocolKind::Anthropic),
                    images: true,
                    max_output_tokens: Some(4096),
                    ..AddModelInput::default()
                }],
            )
            .unwrap();

        let full_id = custom_model_id(&pid, "claude-sonnet-4-5");
        let events: Vec<_> = store
            .stream_model(sample_invocation(&full_id), CancellationToken::new(), None)
            .collect()
            .await;
        let texts: Vec<_> = events.into_iter().map(Result::unwrap).collect();
        assert!(matches!(texts[0], ModelEvent::Start { .. }));
        assert!(
            texts
                .iter()
                .any(|e| matches!(e, ModelEvent::TextDelta(t) if t == "hello"))
        );
        let (_line, raw_req) = req_rx.await.unwrap();
        assert!(
            raw_req
                .to_ascii_lowercase()
                .contains("x-api-key: sk-custom-secret-1234")
        );
    }

    #[tokio::test]
    async fn model_settings_reach_the_upstream_request() {
        let dir = tempfile::tempdir().unwrap();
        let store = ProviderStore::at(dir.path().join("providers.json")).unwrap();
        let sse = "data: {\"choices\":[{\"delta\":{\"content\":\"hello\"}}]}\n\n\
                   data: [DONE]\n\n";
        let (origin, req_rx) = mock_sse_server("/v1/chat/completions", sse).await;
        let (pid, _) = store
            .create_provider(
                "headers",
                &origin,
                ProtocolKind::OpenAiChat,
                Some("k1"),
                Some("sk-custom-secret-1234"),
            )
            .unwrap();
        store
            .add_models(
                &pid,
                vec![AddModelInput {
                    id: "gpt-5".into(),
                    display_name: "GPT-5".into(),
                    system_prompt: Some("Extra rules".into()),
                    headers: vec![ModelHeader {
                        name: "x-model-header".into(),
                        value: "on".into(),
                    }],
                    ..AddModelInput::default()
                }],
            )
            .unwrap();

        let full_id = custom_model_id(&pid, "gpt-5");
        let events: Vec<_> = store
            .stream_model(sample_invocation(&full_id), CancellationToken::new(), None)
            .collect()
            .await;
        let texts: Vec<_> = events.into_iter().map(Result::unwrap).collect();
        assert!(
            texts
                .iter()
                .any(|e| matches!(e, ModelEvent::TextDelta(t) if t == "hello"))
        );
        let (_line, raw_req) = req_rx.await.unwrap();
        assert!(
            raw_req.to_ascii_lowercase().contains("x-model-header: on"),
            "{raw_req}"
        );
        assert!(raw_req.contains("Extra rules"), "{raw_req}");
        assert!(
            raw_req.find("Extra rules").unwrap() < raw_req.find("Be concise").unwrap(),
            "{raw_req}"
        );
    }

    #[tokio::test]
    async fn decides_system_one_request_with_headers_and_system_prompt() {
        use std::collections::BTreeMap;

        use crate::providers::adapters::system_one::{DecisionAnswer, DecisionQuestion};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (tx, rx) = tokio::sync::oneshot::channel();
        tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut buf = vec![0_u8; 16_384];
            let read = socket.read(&mut buf).await.unwrap();
            let req = String::from_utf8_lossy(&buf[..read]).into_owned();
            let _ = tx.send(req);
            let body = r#"{
                "model":"typesafe/jev-1.14",
                "answers":{
                    "verdict":{
                        "type":"choice",
                        "choice":"allow",
                        "probabilities":{"allow":0.97,"block":0.03},
                        "confidence":0.95
                    }
                },
                "usage":{"prompt_tokens":64,"completion_tokens":0}
            }"#;
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            socket.write_all(resp.as_bytes()).await.unwrap();
        });

        let dir = tempfile::tempdir().unwrap();
        let store = ProviderStore::at(dir.path().join("providers.json")).unwrap();
        let (pid, _) = store
            .create_provider(
                "openrouter",
                &format!("http://{addr}"),
                ProtocolKind::OpenAiChat,
                Some("k1"),
                Some("sk-or-secret"),
            )
            .unwrap();
        store
            .add_models(
                &pid,
                vec![AddModelInput {
                    id: "typesafe/jev-1.14".into(),
                    display_name: "Jev 1.14".into(),
                    protocol: Some(ProtocolKind::SystemOne),
                    system_prompt: Some("Follow policy".into()),
                    headers: vec![ModelHeader {
                        name: "x-title".into(),
                        value: "Cursor-BYOK-Next".into(),
                    }],
                    ..AddModelInput::default()
                }],
            )
            .unwrap();

        let full_id = custom_model_id(&pid, "typesafe/jev-1.14");
        let request = DecisionRequest {
            state: serde_json::json!({"command":"git status"}),
            questions: BTreeMap::from([(
                "verdict".to_owned(),
                DecisionQuestion::Choice {
                    instructions: "Allow or block?".to_owned(),
                    criteria: BTreeMap::from([
                        ("allow".to_owned(), "Safe".to_owned()),
                        ("block".to_owned(), "Unsafe".to_owned()),
                    ]),
                },
            )]),
        };
        let response = store
            .decide_model(&full_id, request, CancellationToken::new(), None)
            .await
            .unwrap();
        assert!(matches!(
            response.answers.get("verdict"),
            Some(DecisionAnswer::Choice { selected, .. }) if selected == "allow"
        ));
        assert_eq!(response.usage.and_then(|u| u.input_tokens), Some(64));
        let raw_req = rx.await.unwrap();
        assert!(raw_req.starts_with("POST /v1/systemone "), "{raw_req}");
        assert!(
            raw_req
                .to_ascii_lowercase()
                .contains("authorization: bearer sk-or-secret"),
            "{raw_req}"
        );
        assert!(
            raw_req
                .to_ascii_lowercase()
                .contains("x-title: cursor-byok-next"),
            "{raw_req}"
        );
        assert!(
            raw_req.contains("Follow policy\\n\\nAllow or block?"),
            "{raw_req}"
        );
    }

    async fn assert_call_id_roundtrip(
        store: &ProviderStore,
        provider_name: &str,
        model_id: &str,
        policy: crate::providers::CallIdPolicy,
        long_id: &str,
        expected_id: &str,
    ) {
        use crate::model::{ToolCallContent, ToolDefinition, ToolResultContent};

        let sse: &'static str = Box::leak(
            format!(
                "data: {{\"choices\":[{{\"delta\":{{\"tool_calls\":[{{\"index\":0,\"id\":\"{long_id}\",\"function\":{{\"name\":\"lookup\",\"arguments\":\"{{}}\"}}}}]}},\"finish_reason\":\"tool_calls\"}}]}}\n\n\
                 data: [DONE]\n\n"
            )
            .into_boxed_str(),
        );
        let (origin, rx) = mock_sse_server("/v1/chat/completions", sse).await;
        let (pid, _) = store
            .create_provider(
                provider_name,
                &origin,
                ProtocolKind::OpenAiChat,
                Some("k1"),
                Some("sk-test"),
            )
            .unwrap();
        store
            .add_models(
                &pid,
                vec![AddModelInput {
                    id: model_id.into(),
                    call_id_policy: policy,
                    ..AddModelInput::default()
                }],
            )
            .unwrap();

        let full_id = custom_model_id(&pid, model_id);
        let mut inv = sample_invocation(&full_id);
        inv.request.prompt.tools = vec![ToolDefinition {
            name: "lookup".into(),
            description: String::new(),
            parameters: serde_json::json!({ "type": "object" }),
        }];
        inv.request.history = vec![
            ProjectedMessage {
                message_id: "m1".into(),
                role: Role::Assistant,
                content: ProjectedContent::Assistant {
                    text: String::new(),
                    thinking: String::new(),
                    replay_state: None,
                    calls: vec![ToolCallContent {
                        index: 0,
                        call_id: long_id.to_owned(),
                        name: "lookup".into(),
                        arguments: serde_json::json!({}),
                        raw_arguments: None,
                    }],
                },
            },
            ProjectedMessage {
                message_id: "m2".into(),
                role: Role::Tool,
                content: ProjectedContent::ToolResult(ToolResultContent {
                    call_id: long_id.to_owned(),
                    name: "lookup".into(),
                    content: "ok".into(),
                    is_error: false,
                    provider_parts: Vec::new(),
                }),
            },
        ];

        let events = store
            .stream_model(inv, CancellationToken::new(), None)
            .collect::<Vec<_>>()
            .await
            .into_iter()
            .collect::<Result<Vec<_>>>()
            .unwrap();
        assert!(events.iter().any(|event| matches!(
            event,
            ModelEvent::ToolCallStart { call_id, .. } if call_id == long_id
        )));
        let (_line, raw_req) = rx.await.unwrap();
        assert!(raw_req.contains(expected_id), "{raw_req}");
        if expected_id != long_id {
            assert!(!raw_req.contains(long_id), "{raw_req}");
        }
    }

    #[tokio::test]
    async fn stream_model_respects_per_model_call_id_policy() {
        let long_id = format!("call_{}_thought_sig_{}", "a".repeat(48), "b".repeat(48));
        let dir = tempfile::tempdir().unwrap();
        let store = ProviderStore::at(dir.path().join("providers.json")).unwrap();

        assert_call_id_roundtrip(
            &store,
            "gemini-gw",
            "gemini-2.5-pro",
            crate::providers::CallIdPolicy::Preserve,
            &long_id,
            &long_id,
        )
        .await;
        assert_call_id_roundtrip(
            &store,
            "strict-gw",
            "gpt-4.1",
            crate::providers::CallIdPolicy::Truncate64,
            &long_id,
            &long_id[..64],
        )
        .await;
    }
}
