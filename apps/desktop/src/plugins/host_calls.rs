//! The capabilities a plugin worker may reach: its own network calls, the
//! model request it was registered with, and the protocol adapters.
//!
//! [`PluginWorker`](super::worker::PluginWorker) owns the VM session; native
//! capabilities dispatch here. This module owns what each invocation may do. Splitting them keeps the
//! transport free of policy: the worker cannot widen its own permissions, and
//! every check a plugin bypasses has to be changed here.

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    sync::{Arc, OnceLock},
    time::Duration,
};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::Value;
use tokio::sync::{Mutex, mpsc};
use tokio_util::sync::CancellationToken;

use super::{
    Error, Result,
    invocation::{HostFailureKind, InvocationState},
    manifest::ResourceOriginPolicy,
    origin,
    plugin_fs::PluginFs,
    wire,
};
use crate::{
    calls::CallRecorder,
    providers::adapters::{self, ProtocolKind},
};

/// Per-request deadline for a plugin's unary `fetch` calls. The worker's own
/// unary invocation deadline is longer, so a hanging upstream reports as a
/// network failure rather than a wedged worker.
const NETWORK_REQUEST_TIMEOUT: Duration = Duration::from_secs(60);
/// Handshake/response-header deadline for a plugin's `network.stream` calls.
const STREAM_REQUEST_TIMEOUT: Duration = Duration::from_hours(1);
/// Idle gap allowed between streamed chunks before a `network.stream` call fails.
const STREAM_IDLE_TIMEOUT: Duration = Duration::from_mins(30);
/// A buffered `fetch` reply must fit in memory; the runtime's job count does not
/// bound a hostile plugin's response size.
const MAX_NETWORK_RESPONSE_BYTES: usize = 16 * 1024 * 1024;
/// One streamed reply may run for as long as its upstream takes, so only its
/// total size is capped.
const MAX_STREAM_BYTES: usize = 256 * 1024 * 1024;
/// How many queued lines one `network.stream.read` call returns. The plugin loop
/// asks again immediately, so a small batch keeps the reply bounded.
const STREAM_READ_BATCH: usize = 256;
/// Unread lines buffered between the reader task and the plugin. A stream that
/// outruns its consumer applies backpressure here instead of growing unbounded.
const STREAM_LINE_BUFFER: usize = 256;
/// Streams one invocation may keep open at once. Each holds a reader task and a
/// line queue, so an uncapped count is unbounded work per invocation.
const MAX_STREAMS_PER_INVOCATION: usize = 16;
const MAX_VIEW_EVENT_BYTES: usize = 1024 * 1024;
const HTTP_CONNECT_TIMEOUT: Duration = Duration::from_secs(30);
const HTTP_POOL_IDLE_TIMEOUT: Duration = Duration::from_secs(90);

pub(super) type ViewEmitter = Arc<dyn Fn(&str, &str, Value) -> Result<()> + Send + Sync>;

#[derive(Debug, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct ProtocolStreamInput {
    protocol: String,
    url: String,
    model: String,
    #[serde(default)]
    headers: HashMap<String, String>,
}

/// The payload label used in `HostCall` argument errors.
const HOST_CALL: &str = "plugin host call";

/// The receiving half of one plugin stream, kept for `network.stream.read`.
/// The mutex makes reads sequential, so two `read` calls cannot interleave the
/// lines they return.
pub(super) type StreamLines = Arc<Mutex<mpsc::Receiver<Result<String>>>>;

/// A prepared plugin network call: the request to send, its optional deadline,
/// and the call recorder it was claimed for.
pub(super) struct NetworkRequest {
    pub(super) request: reqwest::RequestBuilder,
    pub(super) timeout: Option<Duration>,
    pub(super) recorder: Option<CallRecorder>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ProxyMode {
    Env,
    Direct,
}

/// Wraps a failed plugin network request, keeping reqwest's own error (and
/// therefore its whole source chain) instead of flattening it into a string,
/// while recording a safe host-observed category on `invocation`.
fn provider_error(invocation: &InvocationState, error: reqwest::Error) -> Error {
    let kind = if error.is_timeout() {
        HostFailureKind::NetworkTimeout
    } else if error.is_connect() {
        HostFailureKind::NetworkConnect
    } else {
        HostFailureKind::NetworkRequest
    };
    invocation.record_host_failure(kind);
    Error::context("plugin network request failed".to_owned(), error)
}

/// What one plugin may reach from inside its worker. Cheap to clone: the worker
/// reader task holds one for the VM generation's lifetime.
#[derive(Clone)]
pub(super) struct HostContext {
    plugin_id: String,
    network_hosts: Arc<HashSet<String>>,
    /// Whether a resource's own origin counts as allowed; the manifest decides.
    resource_origin: bool,
    /// Open streams keyed by stream id, shared across invocations. Entries are
    /// tagged with the owning invocation's cancellation token so the reader task
    /// can drop them when that invocation ends.
    streams: Arc<Mutex<HashMap<String, OpenStream>>>,
    /// Built on the first network call so a plugin with none never pays for it.
    http: OnceLock<reqwest::Client>,
    /// Separate client with proxies disabled so loopback gateways never route
    /// through environment proxy variables.
    http_direct: OnceLock<reqwest::Client>,
    fs: Option<PluginFs>,
    view_emitter: Option<ViewEmitter>,
    #[cfg(test)]
    sdk_projections: Arc<std::sync::atomic::AtomicUsize>,
    #[cfg(test)]
    active_tasks: Arc<std::sync::atomic::AtomicUsize>,
}

/// A stream open under one invocation. Dropping it (via removal or invocation
/// cancellation) frees the reader task through the shared cancellation token.
struct OpenStream {
    lines: StreamLines,
    owner: usize,
    cancellation: CancellationToken,
}

impl Drop for OpenStream {
    fn drop(&mut self) {
        // Removing an EOF/error entry also releases its cleanup waiter.
        self.cancellation.cancel();
    }
}

#[cfg(test)]
pub(super) struct TaskGuard(Arc<std::sync::atomic::AtomicUsize>);
#[cfg(test)]
impl Drop for TaskGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, std::sync::atomic::Ordering::AcqRel);
    }
}

impl HostContext {
    #[cfg(test)]
    pub(super) fn task_guard(&self) -> TaskGuard {
        self.active_tasks
            .fetch_add(1, std::sync::atomic::Ordering::AcqRel);
        TaskGuard(Arc::clone(&self.active_tasks))
    }
    #[cfg(test)]
    pub(super) fn active_task_count(&self) -> usize {
        self.active_tasks.load(std::sync::atomic::Ordering::Acquire)
    }
    /// The context for one plugin, taking its origin policy and static host list.
    pub(super) fn new(
        plugin_id: &str,
        resource_origin: ResourceOriginPolicy,
        network_hosts: Vec<String>,
    ) -> Self {
        Self {
            plugin_id: plugin_id.to_owned(),
            network_hosts: Arc::new(
                network_hosts
                    .into_iter()
                    .map(|host| host.to_ascii_lowercase())
                    .collect(),
            ),
            resource_origin: resource_origin.is_allowed(),
            streams: Arc::new(Mutex::new(HashMap::new())),
            http: OnceLock::new(),
            http_direct: OnceLock::new(),
            fs: None,
            view_emitter: None,
            #[cfg(test)]
            sdk_projections: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
            #[cfg(test)]
            active_tasks: Arc::default(),
        }
    }

    pub(super) fn with_fs(mut self, fs: PluginFs) -> Self {
        self.fs = Some(fs);
        self
    }

    pub(super) fn with_view_emitter(mut self, emitter: ViewEmitter) -> Self {
        self.view_emitter = Some(emitter);
        self
    }

    /// The plugin id this context speaks for, used in worker log lines.
    pub(super) fn plugin_id(&self) -> &str {
        &self.plugin_id
    }

    /// Dispatches one native capability call. An unknown method is a protocol error:
    /// the worker SDK and this side ship together, so a mismatch is a bug rather
    /// than a plugin's mistake.
    pub(super) async fn stream_protocol(
        &self,
        invocation: &InvocationState,
        params: Value,
    ) -> Result<Value> {
        let input: ProtocolStreamInput = serde_json::from_value(params)
            .map_err(|error| Error::Protocol(format!("invalid protocol.stream params: {error}")))?;
        let protocol = ProtocolKind::parse(&input.protocol)?;
        let model = invocation.model()?;
        let prepared =
            adapters::prepare_stream_request(protocol, &input.model, model, input.headers)?;
        let (builder, recorder) = self
            .prepare_request(
                invocation,
                &input.url,
                reqwest::Method::POST,
                &prepared.headers,
                Some(&prepared.body_text),
            )
            .await?;
        let cancellation = invocation.child_cancellation();
        adapters::execute_stream(
            protocol,
            prepared.tool_names,
            builder,
            &cancellation,
            recorder.as_ref(),
            |event| invocation.emit(event),
        )
        .await?;
        Ok(Value::Null)
    }

    pub(super) async fn call(
        &self,
        invocation: &InvocationState,
        method: &str,
        params: Value,
    ) -> Result<Value> {
        match method {
            "network.fetch" => self.fetch(invocation, params).await,
            "network.stream.open" => self.stream_open(invocation, params).await,
            "network.stream.read" => self.stream_read(invocation, params).await,
            "network.stream.close" => {
                self.close_stream(invocation, &params).await?;
                Ok(Value::Null)
            }
            "provider.readRequest" => self.read_request(invocation),
            "view.emit" => self.view_emit(&params),
            "fs.readText" | "fs.writeText" | "fs.readBytes" | "fs.writeBytes" | "fs.list"
            | "fs.mkdir" | "fs.remove" | "fs.exists" => self.call_fs(method, params).await,
            _ => Err(Error::Protocol(format!(
                "unsupported plugin host method: {method}"
            ))),
        }
    }

    fn view_emit(&self, params: &Value) -> Result<Value> {
        let event = required_param_str(params, "event")?;
        if event.is_empty() {
            return Err(Error::Config(
                "plugin view event name must not be empty".into(),
            ));
        }
        let payload = params.get("payload").cloned().unwrap_or(Value::Null);
        let serialized = serde_json::to_vec(&payload).map_err(|error| {
            Error::Config(format!("invalid plugin view event payload: {error}"))
        })?;
        if serialized.len() > MAX_VIEW_EVENT_BYTES {
            return Err(Error::Config(
                "payload_too_large: plugin view event exceeds 1 MiB limit".into(),
            ));
        }
        if let Some(emitter) = &self.view_emitter {
            emitter(&self.plugin_id, event, payload)?;
        }
        Ok(Value::Null)
    }

    async fn call_fs(&self, method: &str, params: Value) -> Result<Value> {
        let fs = self
            .fs
            .clone()
            .ok_or_else(|| Error::Config("plugin filesystem is not configured".into()))?;
        let method_owned = method.to_owned();
        tokio::task::spawn_blocking(move || dispatch_fs(&fs, &method_owned, &params))
            .await
            .map_err(|error| Error::Storage(format!("plugin filesystem task failed: {error}")))?
    }

    #[cfg_attr(
        not(test),
        expect(
            clippy::unused_self,
            reason = "`self` is only read under cfg(test) to count SDK projections"
        )
    )]
    pub(super) fn read_request(&self, invocation: &InvocationState) -> Result<Value> {
        #[cfg(test)]
        self.sdk_projections
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        wire::llm_request(invocation.model()?)
    }

    #[cfg(test)]
    pub(crate) fn sdk_projection_count(&self) -> usize {
        self.sdk_projections
            .load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Validates the target and builds the request a `fetch`/`stream_open` (or
    /// the protocol adapters) will send, claiming the call recorder's request
    /// half when this invocation still has it.
    pub(super) async fn prepare_request(
        &self,
        invocation: &InvocationState,
        raw_url: &str,
        method: reqwest::Method,
        headers: &HashMap<String, String>,
        body: Option<&str>,
    ) -> Result<(reqwest::RequestBuilder, Option<CallRecorder>)> {
        let url = url::Url::parse(raw_url)
            .map_err(|error| Error::context("invalid plugin network URL".to_owned(), error))?;
        if !url.username().is_empty() || url.password().is_some() {
            return Err(Error::Config(
                "plugin network URL must not contain credentials".into(),
            ));
        }
        let host = url
            .host_str()
            .ok_or_else(|| Error::Config("plugin network URL has no host".into()))?
            .to_ascii_lowercase();
        let origin = origin::request_origin(&url)?;
        let allowed_origin = invocation.is_allowed_origin(&origin);
        let allowed_static_host = url.scheme() == "https"
            && invocation.is_static_host_allowed(&self.network_hosts, &host);
        if !(allowed_static_host || (self.resource_origin && allowed_origin)) {
            invocation.record_host_failure(HostFailureKind::AccessDenied);
            if url.scheme() != "https" && !self.resource_origin {
                return Err(Error::Config(
                    "plugin network URL must be HTTPS without credentials".into(),
                ));
            }
            return Err(Error::Config(format!(
                "plugin '{}' cannot access host '{host}'",
                self.plugin_id
            )));
        }
        let proxy_mode = if is_loopback_host(&url) {
            ProxyMode::Direct
        } else {
            ProxyMode::Env
        };
        let client = self.http_client(proxy_mode)?;
        let mut request = client.request(method, url);
        for (name, value) in headers {
            request = request.header(name, value);
        }
        if let Some(body) = body {
            request = request.body(body.to_owned());
        }
        let recorder = invocation.claim_recorder();
        if let Some(recorder) = &recorder {
            recorder
                .request(recorded_request(headers), &recorded_body(body))
                .await;
        }
        Ok((request, recorder))
    }

    fn http_client(&self, proxy_mode: ProxyMode) -> Result<&reqwest::Client> {
        let slot = match proxy_mode {
            ProxyMode::Direct => &self.http_direct,
            ProxyMode::Env => &self.http,
        };
        if let Some(client) = slot.get() {
            return Ok(client);
        }
        let mut builder = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(HTTP_CONNECT_TIMEOUT)
            .pool_idle_timeout(HTTP_POOL_IDLE_TIMEOUT);
        if proxy_mode == ProxyMode::Direct {
            builder = builder.no_proxy();
        }
        let client = builder
            .build()
            .map_err(|error| Error::context("cannot build plugin HTTP client".to_owned(), error))?;
        Ok(slot.get_or_init(|| client))
    }

    pub(super) async fn request(
        &self,
        invocation: &InvocationState,
        params: &Value,
    ) -> Result<NetworkRequest> {
        let raw_url = wire::required_str(params, "url", HOST_CALL)?;
        let method = params
            .get("method")
            .and_then(Value::as_str)
            .unwrap_or("GET")
            .parse::<reqwest::Method>()
            .map_err(|error| Error::context("invalid plugin HTTP method".to_owned(), error))?;
        let mut headers = HashMap::new();
        if let Some(map) = params.get("headers").and_then(Value::as_object) {
            for (name, value) in map {
                let value = value.as_str().ok_or_else(|| {
                    Error::Config(format!("plugin HTTP header '{name}' must be a string"))
                })?;
                headers.insert(name.clone(), value.to_owned());
            }
        }
        let body = params.get("body").and_then(Value::as_str);
        let timeout = parse_timeout_ms(params)?;
        let (request, recorder) = self
            .prepare_request(invocation, raw_url, method, &headers, body)
            .await?;
        Ok(NetworkRequest {
            request,
            timeout,
            recorder,
        })
    }

    async fn fetch(&self, invocation: &InvocationState, params: Value) -> Result<Value> {
        let NetworkRequest {
            request,
            timeout,
            recorder,
            ..
        } = self.request(invocation, &params).await?;
        let timeout = timeout.map_or(NETWORK_REQUEST_TIMEOUT, |requested| {
            requested.min(NETWORK_REQUEST_TIMEOUT)
        });
        let request = request.timeout(timeout);
        let mut response = tokio::select! {
            () = invocation.cancelled() => return Err(Error::Cancelled),
            response = request.send() => response.map_err(|error| provider_error(invocation, error))?,
        };
        let status = response.status().as_u16();
        // The host reports the status and hands the body back unchanged: which
        // request was the provider's catalog lookup, and whether the body parses,
        // is the plugin's judgement, not the host's.
        invocation.record_response_status(status);
        if let Some(recorder) = &recorder {
            recorder.response_headers(status).await;
        }
        if response
            .content_length()
            .zip(u64::try_from(MAX_NETWORK_RESPONSE_BYTES).ok())
            .is_some_and(|(size, max)| size > max)
        {
            invocation.record_host_failure(HostFailureKind::ResponseTooLarge);
            return Err(response_too_large());
        }
        let headers = header_map(&response);
        let mut body = Vec::new();
        loop {
            let chunk = tokio::select! {
                () = invocation.cancelled() => return Err(Error::Cancelled),
                chunk = response.chunk() => chunk.map_err(|error| provider_error(invocation, error))?,
            };
            let Some(chunk) = chunk else { break };
            if chunk.len() > MAX_NETWORK_RESPONSE_BYTES.saturating_sub(body.len()) {
                invocation.record_host_failure(HostFailureKind::ResponseTooLarge);
                return Err(response_too_large());
            }
            body.extend_from_slice(&chunk);
        }
        if let Some(recorder) = &recorder {
            recorder.response_chunk(&body).await;
        }
        Ok(serde_json::json!({
            "status": status,
            "headers": headers,
            "body": String::from_utf8_lossy(&body),
        }))
    }

    async fn stream_open(&self, invocation: &InvocationState, params: Value) -> Result<Value> {
        let NetworkRequest {
            request,
            timeout,
            recorder,
        } = self.request(invocation, &params).await?;
        let timeout = timeout.map_or(STREAM_REQUEST_TIMEOUT, |requested| {
            requested.min(STREAM_REQUEST_TIMEOUT)
        });
        // The stream belongs to this invocation: when the invocation is cancelled
        // the reader task observes the token and stops, and the entry is dropped
        // on the next read/close. A plugin cannot leak one past its call.
        let cancellation = invocation.child_cancellation();
        let response = tokio::select! {
            () = cancellation.cancelled() => return Err(Error::Cancelled),
            () = tokio::time::sleep(timeout) => {
                invocation.record_host_failure(HostFailureKind::NetworkTimeout);
                return Err(Error::Provider(format!(
                    "plugin network stream request timed out after {} milliseconds",
                    timeout.as_millis()
                )));
            }
            response = request.send() => response.map_err(|error| provider_error(invocation, error))?,
        };
        let status = response.status().as_u16();
        invocation.record_response_status(status);
        if let Some(recorder) = &recorder {
            recorder.response_headers(status).await;
        }
        let headers = header_map(&response);
        let stream_id = uuid::Uuid::new_v4().to_string();
        {
            let mut streams = self.streams.lock().await;
            prune_cancelled_streams(&mut streams);
            if streams
                .values()
                .filter(|stream| stream.owner == std::ptr::from_ref(invocation).addr())
                .count()
                >= MAX_STREAMS_PER_INVOCATION
            {
                return Err(Error::Provider(
                    "too many open plugin network streams".into(),
                ));
            }
            let (sender, receiver) = mpsc::channel::<Result<String>>(STREAM_LINE_BUFFER);
            let stream_cancel = cancellation.clone();
            let stream_lifetime = invocation.child_cancellation();
            let open_streams = Arc::clone(&self.streams);
            let cleanup_id = stream_id.clone();
            #[cfg(test)]
            let task_guard = self.task_guard();
            tokio::spawn(async move {
                #[cfg(test)]
                let _task_guard = task_guard;
                stream_body(response, sender, stream_cancel.clone(), recorder).await;
                tokio::select! { () = stream_lifetime.cancelled() => {}, () = stream_cancel.cancelled() => {} }
                open_streams.lock().await.remove(&cleanup_id);
            });
            streams.insert(
                stream_id.clone(),
                OpenStream {
                    lines: Arc::new(Mutex::new(receiver)),
                    owner: std::ptr::from_ref(invocation).addr(),
                    cancellation,
                },
            );
        }
        Ok(serde_json::json!({
            "streamId": stream_id,
            "status": status,
            "headers": headers,
        }))
    }

    async fn stream_read(&self, invocation: &InvocationState, params: Value) -> Result<Value> {
        let stream_id = wire::required_str(&params, "streamId", HOST_CALL)?;
        // Clone out the handle and release the map guard before waiting: the lock
        // must not be held across `recv()`.
        let lines_handle = {
            let mut streams = self.streams.lock().await;
            prune_cancelled_streams(&mut streams);
            streams
                .get(stream_id)
                .filter(|stream| stream.owner == std::ptr::from_ref(invocation).addr())
                .map(|stream| Arc::clone(&stream.lines))
                .ok_or_else(|| Error::Protocol(format!("unknown plugin stream: {stream_id}")))?
        };
        let mut receiver = lines_handle.lock().await;
        let mut lines = Vec::with_capacity(STREAM_READ_BATCH);
        match receiver.recv().await {
            Some(Ok(line)) => lines.push(line),
            Some(Err(error)) => {
                drop(receiver);
                self.streams.lock().await.remove(stream_id);
                return Err(error);
            }
            None => {
                drop(receiver);
                self.streams.lock().await.remove(stream_id);
                return Ok(serde_json::json!({ "lines": [], "done": true }));
            }
        }
        while lines.len() < STREAM_READ_BATCH {
            match receiver.try_recv() {
                Ok(Ok(line)) => lines.push(line),
                Ok(Err(error)) => {
                    drop(receiver);
                    self.streams.lock().await.remove(stream_id);
                    return Err(error);
                }
                Err(_) => break,
            }
        }
        Ok(serde_json::json!({ "lines": lines, "done": false }))
    }

    /// Removes one stream, cancelling its reader task.
    async fn close_stream(&self, invocation: &InvocationState, params: &Value) -> Result<()> {
        let stream_id = wire::required_str(params, "streamId", HOST_CALL)?;
        let mut streams = self.streams.lock().await;
        if streams
            .get(stream_id)
            .is_some_and(|stream| stream.owner != std::ptr::from_ref(invocation).addr())
        {
            return Err(Error::Protocol("unknown plugin stream".into()));
        }
        if let Some(stream) = streams.remove(stream_id) {
            stream.cancellation.cancel();
        }
        Ok(())
    }
}

/// Drops streams whose owning invocation was cancelled, so a plugin that never
/// calls `network.stream.close` cannot keep a reader task alive past its call.
fn prune_cancelled_streams(streams: &mut HashMap<String, OpenStream>) {
    streams.retain(|_, stream| !stream.cancellation.is_cancelled());
}

/// Splits a streaming reply into lines for `network.stream.read`, forwarding each
/// line as soon as its terminator arrives.
async fn stream_body(
    response: reqwest::Response,
    sender: mpsc::Sender<Result<String>>,
    cancellation: CancellationToken,
    recorder: Option<CallRecorder>,
) {
    use futures_util::StreamExt;
    let mut body = response.bytes_stream();
    let mut buffered = Vec::<u8>::new();
    let mut total = 0_usize;
    loop {
        let chunk = tokio::select! {
            () = cancellation.cancelled() => {
                send_terminal(&sender, Err(Error::Cancelled), &cancellation).await;
                return;
            }
            () = tokio::time::sleep(STREAM_IDLE_TIMEOUT) => {
                fail(
                    &sender,
                    &format!(
                        "plugin network stream idle timeout: no events received for {} seconds",
                        STREAM_IDLE_TIMEOUT.as_secs()
                    ),
                    &cancellation,
                )
                .await;
                return;
            }
            chunk = body.next() => chunk,
        };
        let Some(chunk) = chunk else { break };
        let Ok(chunk) = chunk else {
            fail(&sender, "cannot read plugin network stream", &cancellation).await;
            return;
        };
        total = total.saturating_add(chunk.len());
        if total > MAX_STREAM_BYTES {
            fail(
                &sender,
                "plugin network stream is larger than allowed",
                &cancellation,
            )
            .await;
            return;
        }
        if let Some(recorder) = &recorder {
            recorder.response_chunk(&chunk).await;
        }
        buffered.extend_from_slice(&chunk);
        // Drain forwards as each line is consumed, so a line that keeps arriving
        // in pieces never re-scans the whole buffer.
        let mut consumed = 0;
        while let Some(relative) = buffered[consumed..].iter().position(|byte| *byte == b'\n') {
            let end = consumed + relative;
            let raw = &buffered[consumed..end];
            let line = raw.strip_suffix(b"\r").unwrap_or(raw);
            consumed = end + 1;
            // The receiver may be full because the plugin stopped reading; the
            // cancellation branch means that no longer blocks this task forever.
            if !send_line(
                &sender,
                String::from_utf8_lossy(line).into_owned(),
                &cancellation,
            )
            .await
            {
                return;
            }
        }
        buffered.copy_within(consumed.., 0);
        buffered.truncate(buffered.len() - consumed);
    }
    if !buffered.is_empty() {
        let line = String::from_utf8_lossy(&buffered).into_owned();
        let _ = send_line(&sender, line, &cancellation).await;
    }
}

/// Sends one line unless the invocation was cancelled. Returns whether the send
/// completed (so the caller knows whether to keep reading).
async fn send_line(
    sender: &mpsc::Sender<Result<String>>,
    line: String,
    cancellation: &CancellationToken,
) -> bool {
    tokio::select! {
        () = cancellation.cancelled() => false,
        result = sender.send(Ok(line)) => result.is_ok(),
    }
}

async fn fail(
    sender: &mpsc::Sender<Result<String>>,
    message: &str,
    cancellation: &CancellationToken,
) {
    send_terminal(sender, Err(Error::Provider(message.into())), cancellation).await;
}

/// Delivers a terminal message unless the invocation was cancelled; a full queue
/// is not awaited past cancellation.
async fn send_terminal(
    sender: &mpsc::Sender<Result<String>>,
    message: Result<String>,
    cancellation: &CancellationToken,
) {
    tokio::select! {
        () = cancellation.cancelled() => {}
        _ = sender.send(message) => {}
    }
}

fn parse_timeout_ms(params: &Value) -> Result<Option<Duration>> {
    let Some(raw) = params.get("timeoutMs") else {
        return Ok(None);
    };
    if raw.is_null() {
        return Ok(None);
    }
    let ms = raw
        .as_u64()
        .filter(|ms| *ms > 0)
        .ok_or_else(|| Error::Config("plugin HTTP timeoutMs must be a positive integer".into()))?;
    Ok(Some(Duration::from_millis(ms)))
}

fn response_too_large() -> Error {
    Error::Provider("plugin network response is larger than allowed".into())
}

/// The headers a call recorder keeps: every header but the credentials, so a
/// recorded call shows its shape without storing a key.
fn recorded_request(headers: &HashMap<String, String>) -> Value {
    let mut recorded = serde_json::Map::new();
    for (name, value) in headers {
        if !crate::calls::is_sensitive_header(name) {
            recorded.insert(name.clone(), value.clone().into());
        }
    }
    Value::Object(recorded)
}

/// A request body as JSON when it is JSON, so the call log shows a tree rather
/// than an escaped string.
fn recorded_body(body: Option<&str>) -> Value {
    body.map_or(Value::Null, |body| {
        serde_json::from_str(body).unwrap_or_else(|_| body.into())
    })
}

/// The response headers as a plain map, dropping any whose value is not text.
fn header_map(response: &reqwest::Response) -> BTreeMap<String, String> {
    response
        .headers()
        .iter()
        .filter_map(|(name, value)| {
            value
                .to_str()
                .ok()
                .map(|value| (name.to_string(), value.to_string()))
        })
        .collect()
}

fn dispatch_fs(fs: &PluginFs, method: &str, params: &Value) -> Result<Value> {
    match method {
        "fs.readText" => Ok(Value::String(
            fs.read_text(required_param_str(params, "path")?)?,
        )),
        "fs.writeText" => {
            fs.write_text(
                required_param_str(params, "path")?,
                required_param_str(params, "content")?,
            )?;
            Ok(Value::Null)
        }
        "fs.readBytes" => {
            let bytes = fs.read_bytes(required_param_str(params, "path")?)?;
            Ok(Value::String(STANDARD.encode(bytes)))
        }
        "fs.writeBytes" => {
            let decoded = STANDARD
                .decode(required_param_str(params, "contentBase64")?)
                .map_err(|error| Error::Config(format!("invalid base64 payload: {error}")))?;
            fs.write_bytes(required_param_str(params, "path")?, &decoded)?;
            Ok(Value::Null)
        }
        "fs.list" => {
            let rel = match params.get("path") {
                None | Some(Value::Null) => ".",
                Some(Value::String(value)) => value.as_str(),
                Some(_) => {
                    return Err(Error::Config(
                        "invalid plugin fs parameter 'path': expected string".into(),
                    ));
                }
            };
            serde_json::to_value(fs.list(rel)?)
                .map_err(|error| Error::Protocol(format!("failed to encode fs list: {error}")))
        }
        "fs.mkdir" => {
            fs.mkdir(required_param_str(params, "path")?)?;
            Ok(Value::Null)
        }
        "fs.remove" => {
            fs.remove(required_param_str(params, "path")?)?;
            Ok(Value::Null)
        }
        "fs.exists" => Ok(Value::Bool(fs.exists(required_param_str(params, "path")?)?)),
        _ => Err(Error::Protocol(format!(
            "unsupported plugin fs method: {method}"
        ))),
    }
}

fn is_loopback_host(url: &url::Url) -> bool {
    match url.host() {
        Some(url::Host::Domain(domain)) => domain.eq_ignore_ascii_case("localhost"),
        Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
        Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
        None => false,
    }
}

fn required_param_str<'a>(params: &'a Value, field: &str) -> Result<&'a str> {
    params.get(field).and_then(Value::as_str).ok_or_else(|| {
        Error::Config(format!(
            "missing or invalid plugin host parameter '{field}'"
        ))
    })
}

#[cfg(test)]
mod tests {
    use super::is_loopback_host;

    #[test]
    fn loopback_detection_matches_local_hosts_and_ignores_remote_hosts() {
        for raw in [
            "http://127.0.0.1:3425/v1/models",
            "http://localhost:3425/v1/models",
            "http://LOCALHOST/v1/models",
            "http://[::1]:3425/v1/models",
        ] {
            let url = url::Url::parse(raw).unwrap();
            assert!(is_loopback_host(&url), "expected loopback for {raw}");
        }
        for raw in [
            "https://api.example.com/v1/models",
            "http://192.168.1.2:3425/v1/models",
        ] {
            let url = url::Url::parse(raw).unwrap();
            assert!(!is_loopback_host(&url), "expected non-loopback for {raw}");
        }
    }
}
