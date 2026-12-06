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
    adapters::{self, ProtocolKind},
    store::ResolvedCallTarget,
};

const HTTP_CONNECT_TIMEOUT: Duration = Duration::from_secs(30);
const HTTP_POOL_IDLE_TIMEOUT: Duration = Duration::from_secs(90);
const STREAM_EVENT_BUFFER: usize = 4096;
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
        ProtocolKind::OpenAiChat | ProtocolKind::OpenAiResponses => {
            HashMap::from([("authorization".into(), format!("Bearer {secret}"))])
        }
        ProtocolKind::Anthropic => HashMap::from([("x-api-key".into(), secret.to_owned())]),
    }
}

pub(crate) fn resolve_endpoint(base_url: &str, protocol: ProtocolKind) -> Result<String> {
    let trimmed = base_url.trim().trim_end_matches('/');
    let parsed = Url::parse(trimmed)
        .map_err(|error| Error::Config(format!("invalid provider base URL: {error}")))?;
    let suffix = match protocol {
        ProtocolKind::OpenAiChat => "/chat/completions",
        ProtocolKind::OpenAiResponses => "/responses",
        ProtocolKind::Anthropic => "/messages",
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
    for suffix in ["/chat/completions", "/responses", "/messages"] {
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
}
