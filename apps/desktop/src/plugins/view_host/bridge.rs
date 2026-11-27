//! Bridges live plugin NSH Views (`HostChannel` / `nsh/host`) to their
//! owning plugin manifest, worker runtime, and monotonic notification stream.

use std::{
    collections::{HashMap, HashSet},
    future::Future,
    pin::Pin,
    sync::{
        Arc, OnceLock,
        atomic::{AtomicU64, Ordering},
    },
    time::Instant,
};

use nsh_engine::HostChannel;
use parking_lot::{Mutex, RwLock};
use serde_json::{Value as JsonValue, json};
use tokio::{
    runtime::{Handle, Runtime},
    sync::{OwnedSemaphorePermit, Semaphore},
};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::plugins::{Error, Result, manifest::PluginManifest};

pub(crate) const MAX_BRIDGE_PAYLOAD_BYTES: usize = 1024 * 1024;
const MAX_CONCURRENT_VIEW_CALLS: usize = 16;
const MAX_SUBSCRIPTIONS: usize = 64;
const OPEN_URL_RATE: f64 = 1.0;
const OPEN_URL_BURST: f64 = 3.0;

pub(crate) type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;
pub(crate) type ViewCommandFn = Arc<
    dyn Fn(String, String, JsonValue, CancellationToken) -> BoxFuture<'static, Result<JsonValue>>
        + Send
        + Sync,
>;
pub(crate) type UrlOpenerFn = Arc<dyn Fn(&str) -> Result<()> + Send + Sync>;

struct ActiveViewSession {
    instance_id: String,
    channel: HostChannel,
    subscriptions: Arc<Mutex<HashSet<String>>>,
    cancel: CancellationToken,
}

struct PluginBridgeState {
    seq: Arc<AtomicU64>,
    semaphore: Arc<Semaphore>,
    active: Option<ActiveViewSession>,
    url_limiter: UrlLimiter,
}

struct UrlLimiter {
    tokens: f64,
    last: Instant,
}

impl UrlLimiter {
    fn new() -> Self {
        Self {
            tokens: OPEN_URL_BURST,
            last: Instant::now(),
        }
    }

    fn allow(&mut self) -> bool {
        let now = Instant::now();
        let elapsed = now.saturating_duration_since(self.last).as_secs_f64();
        self.tokens = (self.tokens + elapsed * OPEN_URL_RATE).min(OPEN_URL_BURST);
        self.last = now;
        if self.tokens >= 1.0 {
            self.tokens -= 1.0;
            true
        } else {
            false
        }
    }
}

impl PluginBridgeState {
    fn new() -> Self {
        Self {
            seq: Arc::new(AtomicU64::new(0)),
            semaphore: Arc::new(Semaphore::new(MAX_CONCURRENT_VIEW_CALLS)),
            active: None,
            url_limiter: UrlLimiter::new(),
        }
    }
}

/// Drops the active session slot when the platform View drops, unless a newer
/// View session for the same plugin has already replaced it.
pub(crate) struct ViewSessionGuard {
    registry: Arc<PluginViewRegistry>,
    plugin_id: String,
    instance_id: String,
}

impl Drop for ViewSessionGuard {
    fn drop(&mut self) {
        self.registry
            .close_instance(&self.plugin_id, &self.instance_id);
    }
}

/// Owns the per-plugin `HostChannel` registry, monotonic notification sequence,
/// single active View slot, concurrency semaphore, and URL opener policy.
pub(crate) struct PluginViewRegistry {
    handle: OnceLock<Handle>,
    states: Mutex<HashMap<String, PluginBridgeState>>,
    manifests: RwLock<HashMap<String, Arc<PluginManifest>>>,
    runner: ViewCommandFn,
    url_opener: RwLock<UrlOpenerFn>,
}

fn fallback_bridge_runtime() -> &'static Runtime {
    static BRIDGE_RUNTIME: OnceLock<Runtime> = OnceLock::new();
    BRIDGE_RUNTIME.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .thread_name("plugin-view-bridge")
            .build()
            .expect("plugin view bridge runtime builds")
    })
}

impl PluginViewRegistry {
    pub(crate) fn with_runner(runner: ViewCommandFn) -> Self {
        let system_open: UrlOpenerFn = Arc::new(|raw_url: &str| {
            open::that(raw_url)
                .map_err(|error| Error::Runtime(format!("failed to open browser URL: {error}")))
        });
        let handle = OnceLock::new();
        if let Ok(current) = Handle::try_current() {
            let _ = handle.set(current);
        }
        Self {
            handle,
            states: Mutex::new(HashMap::new()),
            manifests: RwLock::new(HashMap::new()),
            runner,
            url_opener: RwLock::new(system_open),
        }
    }

    pub(crate) fn register_manifest(&self, manifest: Arc<PluginManifest>) {
        self.manifests.write().insert(manifest.id.clone(), manifest);
    }

    pub(crate) fn unregister_manifest(&self, plugin_id: &str) {
        self.manifests.write().remove(plugin_id);
    }

    pub(crate) fn configure_registered_channel(
        self: &Arc<Self>,
        plugin_id: &str,
        view_id: &str,
        channel: &HostChannel,
    ) -> Option<ViewSessionGuard> {
        let manifest = self.manifests.read().get(plugin_id).cloned()?;
        if !manifest.ui_views().iter().any(|view| view.id == view_id) {
            return None;
        }
        Some(self.configure_channel(manifest, view_id, channel))
    }

    fn runtime_handle(&self) -> Handle {
        self.handle
            .get_or_init(|| {
                Handle::try_current().unwrap_or_else(|_| fallback_bridge_runtime().handle().clone())
            })
            .clone()
    }

    #[cfg(test)]
    pub(crate) fn set_url_opener(&self, opener: UrlOpenerFn) {
        *self.url_opener.write() = opener;
    }

    /// Binds one platform `HostChannel` as the plugin's sole active View,
    /// replacing and cancelling any previously open View for the same plugin.
    pub(crate) fn configure_channel(
        self: &Arc<Self>,
        manifest: Arc<PluginManifest>,
        view_id: &str,
        channel: &HostChannel,
    ) -> ViewSessionGuard {
        let plugin_id = manifest.id.clone();
        let instance_id = Uuid::new_v4().to_string();
        let cancel = CancellationToken::new();
        let subscriptions = Arc::new(Mutex::new(HashSet::new()));

        let (seq, semaphore) = {
            let mut states = self.states.lock();
            let state = states
                .entry(plugin_id.clone())
                .or_insert_with(PluginBridgeState::new);
            if let Some(previous) = state.active.replace(ActiveViewSession {
                instance_id: instance_id.clone(),
                channel: channel.clone(),
                subscriptions: Arc::clone(&subscriptions),
                cancel: cancel.clone(),
            }) {
                previous.cancel.cancel();
            }
            (Arc::clone(&state.seq), Arc::clone(&state.semaphore))
        };

        let mut params = channel.params();
        params.insert("pluginId".into(), JsonValue::String(plugin_id.clone()));
        params.insert("viewId".into(), JsonValue::String(view_id.to_owned()));
        params.insert("instanceId".into(), JsonValue::String(instance_id.clone()));
        channel.set_params(params);

        let context = ChannelContext {
            registry: Arc::clone(self),
            manifest,
            view_id: view_id.to_owned(),
            seq,
            semaphore,
            subscriptions,
            cancel,
        };
        install_channel_handlers(channel, &context);

        ViewSessionGuard {
            registry: Arc::clone(self),
            plugin_id,
            instance_id,
        }
    }

    /// Sends one event from the plugin backend worker to the plugin's single
    /// active View if subscribed; drops quietly otherwise while advancing the
    /// plugin's monotonic sequence counter when delivered.
    pub(crate) fn emit(&self, plugin_id: &str, event: &str, payload: &JsonValue) -> Result<()> {
        let serialized = serde_json::to_vec(payload).map_err(|error| {
            Error::Config(format!("invalid plugin view event payload: {error}"))
        })?;
        if serialized.len() > MAX_BRIDGE_PAYLOAD_BYTES {
            return Err(Error::Config(
                "payload_too_large: plugin view event exceeds 1 MiB limit".into(),
            ));
        }

        let states = self.states.lock();
        let Some(state) = states.get(plugin_id) else {
            return Ok(());
        };
        let Some(active) = state.active.as_ref() else {
            return Ok(());
        };
        if active.cancel.is_cancelled() || !active.subscriptions.lock().contains(event) {
            return Ok(());
        }
        let next_seq = state.seq.fetch_add(1, Ordering::SeqCst) + 1;
        let frame = json!({
            "event": event,
            "seq": next_seq,
            "payload": payload,
        });
        let _ = active.channel.send("plugin.event", frame);
        Ok(())
    }

    /// Cancels and closes any active View for `plugin_id` (e.g. during uninstall or update).
    pub(crate) fn close_plugin(&self, plugin_id: &str) {
        let mut states = self.states.lock();
        if let Some(state) = states.get_mut(plugin_id)
            && let Some(active) = state.active.take()
        {
            active.cancel.cancel();
        }
    }

    #[cfg(test)]
    pub(crate) fn current_seq(&self, plugin_id: &str) -> u64 {
        self.states
            .lock()
            .get(plugin_id)
            .map_or(0, |state| state.seq.load(Ordering::SeqCst))
    }

    fn close_instance(&self, plugin_id: &str, instance_id: &str) {
        let mut states = self.states.lock();
        let Some(state) = states.get_mut(plugin_id) else {
            return;
        };
        if state
            .active
            .as_ref()
            .is_some_and(|active| active.instance_id == instance_id)
            && let Some(active) = state.active.take()
        {
            active.cancel.cancel();
        }
    }

    fn runner(&self) -> ViewCommandFn {
        Arc::clone(&self.runner)
    }

    fn url_opener(&self) -> UrlOpenerFn {
        Arc::clone(&self.url_opener.read())
    }

    fn allow_open_url(&self, plugin_id: &str) -> bool {
        let mut states = self.states.lock();
        states
            .entry(plugin_id.to_owned())
            .or_insert_with(PluginBridgeState::new)
            .url_limiter
            .allow()
    }
}

#[derive(Clone)]
struct ChannelContext {
    registry: Arc<PluginViewRegistry>,
    manifest: Arc<PluginManifest>,
    view_id: String,
    seq: Arc<AtomicU64>,
    semaphore: Arc<Semaphore>,
    subscriptions: Arc<Mutex<HashSet<String>>>,
    cancel: CancellationToken,
}

fn install_channel_handlers(channel: &HostChannel, ctx: &ChannelContext) {
    let call_ctx = ctx.clone();
    channel.handle("plugin.call", move |call| {
        handle_plugin_call(&call_ctx, call);
    });

    let sub_ctx = ctx.clone();
    channel.handle("plugin.sub", move |call| {
        handle_plugin_sub(&sub_ctx, call);
    });

    let url_ctx = ctx.clone();
    channel.handle("plugin.openUrl", move |call| {
        handle_open_url(&url_ctx, call);
    });

    channel.handle_open_url(|request| {
        request.handled();
    });
}

fn handle_plugin_call(ctx: &ChannelContext, mut call: nsh_engine::HostCall) {
    if ctx.cancel.is_cancelled() {
        call.reject("closed: plugin view is no longer active");
        return;
    }
    if payload_exceeds_limit(call.data()) {
        call.reject("payload_too_large: request exceeds 1 MiB limit");
        return;
    }
    let payload = call.take_data();
    let Some(obj) = payload.as_object() else {
        call.reject("invalid_params: plugin.call payload must be a JSON object");
        return;
    };
    for key in obj.keys() {
        if key != "method" && key != "params" {
            let reason = format!("invalid_params: unexpected plugin.call field '{key}'");
            call.reject(reason);
            return;
        }
    }
    let Some(method) = obj.get("method").and_then(JsonValue::as_str) else {
        call.reject("invalid_params: missing string 'method'");
        return;
    };
    let params = obj.get("params").cloned().unwrap_or(JsonValue::Null);

    let validated = match ctx.manifest.validate_method_call(method, &params) {
        Ok(validated) => validated,
        Err(error) => {
            call.reject(format_bridge_error(&error));
            return;
        }
    };

    let Ok(permit) = Arc::clone(&ctx.semaphore).try_acquire_owned() else {
        call.reject("busy: concurrent plugin call limit reached");
        return;
    };

    let runner = ctx.registry.runner();
    let seq0 = ctx.seq.load(Ordering::SeqCst);
    let plugin_id = ctx.manifest.id.clone();
    let view_id = ctx.view_id.clone();
    let method_name = method.to_owned();
    let session_cancel = ctx.cancel.clone();

    ctx.registry
        .runtime_handle()
        .spawn(execute_call_task(CallTask {
            call,
            permit,
            runner,
            plugin_id,
            view_id,
            method_name,
            params,
            seq0,
            timeout: validated.timeout,
            session_cancel,
        }));
}

struct CallTask {
    call: nsh_engine::HostCall,
    permit: OwnedSemaphorePermit,
    runner: ViewCommandFn,
    plugin_id: String,
    view_id: String,
    method_name: String,
    params: JsonValue,
    seq0: u64,
    timeout: std::time::Duration,
    session_cancel: CancellationToken,
}

async fn execute_call_task(task: CallTask) {
    let CallTask {
        call,
        permit,
        runner,
        plugin_id,
        view_id,
        method_name,
        params,
        seq0,
        timeout,
        session_cancel,
    } = task;
    let started = Instant::now();
    let call_cancel = session_cancel.child_token();
    let future = runner(
        plugin_id.clone(),
        method_name.clone(),
        params,
        call_cancel.clone(),
    );

    let status: &'static str;
    tokio::select! {
        biased;
        () = session_cancel.cancelled() => {
            call_cancel.cancel();
            drop(permit);
            status = "closed";
            call.reject("closed: plugin view was closed or replaced");
        }
        outcome = tokio::time::timeout(timeout, future) => {
            drop(permit);
            if session_cancel.is_cancelled() {
                status = "closed";
                call.reject("closed: plugin view was closed or replaced");
            } else {
                match outcome {
                    Ok(Ok(result)) => {
                        match serde_json::to_vec(&result) {
                            Ok(bytes) if bytes.len() <= MAX_BRIDGE_PAYLOAD_BYTES => {
                                status = "ok";
                                call.resolve(json!({ "ok": true, "result": result, "seq": seq0 }));
                            }
                            Ok(_) => {
                                status = "payload_too_large";
                                call.reject("payload_too_large: plugin response exceeds 1 MiB limit");
                            }
                            Err(error) => {
                                status = "error";
                                call.reject(format!("protocol: invalid plugin result: {error}"));
                            }
                        }
                    }
                    Ok(Err(error)) => {
                        status = match error {
                            Error::Timeout(_) => "timeout",
                            Error::Busy(_) => "busy",
                            Error::Cancelled => "closed",
                            _ => "error",
                        };
                        call.reject(format_bridge_error(&error));
                    }
                    Err(_) => {
                        call_cancel.cancel();
                        status = "timeout";
                        call.reject("timeout: plugin method call timed out");
                    }
                }
            }
        }
    }

    tracing::info!(
        target: "plugin_bridge",
        plugin_id = %plugin_id,
        view_id = %view_id,
        method = %method_name,
        status,
        duration_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
        "plugin view call finished"
    );
}

fn handle_plugin_sub(ctx: &ChannelContext, call: nsh_engine::HostCall) {
    if ctx.cancel.is_cancelled() {
        call.reject("closed: plugin view is no longer active");
        return;
    }
    if payload_exceeds_limit(call.data()) {
        call.reject("payload_too_large: subscription exceeds 1 MiB limit");
        return;
    }
    let Some(events_raw) = call.data().get("events").and_then(JsonValue::as_array) else {
        call.reject("invalid_params: missing 'events' array");
        return;
    };
    if events_raw.len() > MAX_SUBSCRIPTIONS {
        call.reject("invalid_params: subscription limit is 64 events");
        return;
    }
    let mut events = HashSet::with_capacity(events_raw.len());
    let mut list = Vec::with_capacity(events_raw.len());
    for item in events_raw {
        let Some(name) = item.as_str().filter(|value| !value.is_empty()) else {
            call.reject("invalid_params: subscription event names must be non-empty strings");
            return;
        };
        if events.insert(name.to_owned()) {
            list.push(name.to_owned());
        }
    }
    if events.len() > MAX_SUBSCRIPTIONS {
        call.reject("invalid_params: subscription limit is 64 events");
        return;
    }
    *ctx.subscriptions.lock() = events;
    call.resolve(json!({ "ok": true, "events": list }));
}

fn handle_open_url(ctx: &ChannelContext, call: nsh_engine::HostCall) {
    if ctx.cancel.is_cancelled() {
        call.reject("closed: plugin view is no longer active");
        return;
    }
    if payload_exceeds_limit(call.data()) {
        call.reject("payload_too_large: request exceeds 1 MiB limit");
        return;
    }
    let Some(raw_url) = call.data().get("url").and_then(JsonValue::as_str) else {
        call.reject("invalid_params: missing string 'url'");
        return;
    };
    let parsed = match url::Url::parse(raw_url) {
        Ok(url) => url,
        Err(error) => {
            call.reject(format!("invalid_params: invalid url: {error}"));
            return;
        }
    };
    if parsed.scheme() != "https" && parsed.scheme() != "http" {
        call.reject("denied: only http and https URLs may be opened");
        return;
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        call.reject("denied: URL must not contain credentials");
        return;
    }
    let Some(host) = parsed.host_str().map(str::to_ascii_lowercase) else {
        call.reject("denied: URL has no host");
        return;
    };
    let allowed: HashSet<String> = ctx
        .manifest
        .network_hosts()
        .into_iter()
        .map(|entry| entry.to_ascii_lowercase())
        .collect();
    if !allowed.contains(&host) {
        call.reject(format!(
            "denied: host '{host}' is not allowed in permissions.network"
        ));
        return;
    }

    if !ctx.registry.allow_open_url(&ctx.manifest.id) {
        call.reject("busy: openUrl rate limited");
        return;
    }

    let opener = ctx.registry.url_opener();
    let owned_url = parsed.as_str().to_owned();
    ctx.registry.runtime_handle().spawn(async move {
        let outcome = tokio::task::spawn_blocking(move || opener(&owned_url)).await;
        match outcome {
            Ok(Ok(())) => call.resolve(json!({ "ok": true })),
            Ok(Err(error)) => call.reject(format_bridge_error(&error)),
            Err(error) => call.reject(format!("runtime: failed to join URL opener task: {error}")),
        }
    });
}

fn payload_exceeds_limit(value: &JsonValue) -> bool {
    serde_json::to_vec(value).is_ok_and(|bytes| bytes.len() > MAX_BRIDGE_PAYLOAD_BYTES)
}

fn format_bridge_error(error: &Error) -> String {
    match error {
        Error::Timeout(_) => "timeout: plugin method call timed out".into(),
        Error::Busy(_) => "busy: plugin is busy".into(),
        Error::Cancelled => "closed: plugin view was cancelled".into(),
        Error::NotFound(message)
        | Error::Config(message)
        | Error::Protocol(message)
        | Error::Provider(message)
        | Error::Runtime(message)
        | Error::Storage(message) => sanitize_bridge_message(message),
        _ => "error: plugin method failed".into(),
    }
}

fn sanitize_bridge_message(message: &str) -> String {
    let first = message.lines().next().unwrap_or(message);
    if first.contains('/') || first.contains('\\') {
        return first.split_once(':').map_or_else(
            || "error: plugin method failed".into(),
            |(code, _)| format!("{code}: plugin method failed"),
        );
    }
    first.to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use nsh_core::{ApproxTextEngine, MountBatch, platform::Os};
    use nsh_engine::{Bundle, Capabilities, Engine, EngineConfig, MountSink, Policy};
    use std::sync::atomic::AtomicBool;
    use tokio::sync::{Notify, mpsc};

    #[derive(Default)]
    struct TestSink;

    impl MountSink for TestSink {
        fn submit(&self, _batch: MountBatch) {}
        fn report_error(&self, _message: &str) {}
    }

    fn test_manifest(methods: &JsonValue, network: &[&str]) -> Arc<PluginManifest> {
        Arc::new(
            serde_json::from_value(json!({
                "apiVersion": 1,
                "id": "dev.example.bridge",
                "name": "Bridge",
                "version": "1.0.0",
                "icon": "assets/icon.svg",
                "entry": "main.js",
                "ui": {
                    "entry": "ui/bundle.js",
                    "views": [{ "id": "main", "displayName": "Main" }]
                },
                "methods": methods,
                "permissions": {
                    "network": network,
                    "resourceOrigin": false
                }
            }))
            .expect("manifest should parse"),
        )
    }

    fn start_test_engine(
        code: &str,
        channel: &HostChannel,
    ) -> (Engine, mpsc::UnboundedReceiver<JsonValue>) {
        let (tx, rx) = mpsc::unbounded_channel();
        channel.handle("test.report", move |call| {
            let _ = tx.send(call.data().clone());
            call.resolve(json!({ "ok": true }));
        });
        let caps = Capabilities::from_json(&json!({ "host": ["plugin.*", "test.*"] }))
            .expect("test capabilities parse");
        let bundle = Bundle::source(code.to_owned()).with_policy(Policy {
            harden: true,
            declared: Some(caps.clone()),
            granted: Some(caps),
        });
        let mut config = EngineConfig::new(bundle);
        config.host = channel.clone();
        config.environment.os = Os::MacOs;
        let engine =
            Engine::start(config, || ApproxTextEngine, TestSink).expect("test engine should start");
        (engine, rx)
    }

    #[tokio::test]
    async fn call_validation_runs_five_step_checks_in_order() {
        let invoked = Arc::new(AtomicBool::new(false));
        let invoked_flag = Arc::clone(&invoked);
        let registry = Arc::new(PluginViewRegistry::with_runner(Arc::new(
            move |_plugin, _method, params, _cancel| {
                invoked_flag.store(true, Ordering::SeqCst);
                Box::pin(async move { Ok(json!({ "echo": params })) })
            },
        )));

        let manifest = test_manifest(
            &json!([
                {
                    "id": "echo",
                    "params": {
                        "count": { "type": "number", "required": true }
                    }
                },
                {
                    "id": "unlisted.net",
                    "network": ["evil.example.com"]
                }
            ]),
            &["api.example.com"],
        );
        let channel = HostChannel::new();
        let guard = registry.configure_channel(manifest, "main", &channel);

        let (_engine, mut rx) = start_test_engine(
            r#"
            import { host } from "nsh";
            async function run() {
              const out = [];
              for (const call of [
                { method: "missing" },
                { method: "echo", params: {} },
                { method: "echo", params: { count: 1, extra: true } },
                { method: "unlisted.net", params: {} },
                { method: "echo", params: { count: 42 } },
              ]) {
                try {
                  out.push({ ok: true, data: await host.call("plugin.call", call) });
                } catch (e) {
                  out.push({ ok: false, err: String(e?.message ?? e) });
                }
              }
              await host.call("test.report", { params: host.params, out });
            }
            run();
            "#,
            &channel,
        );

        let report = tokio::time::timeout(std::time::Duration::from_secs(5), rx.recv())
            .await
            .expect("report timeout")
            .expect("report payload");
        assert_eq!(report["params"]["pluginId"], "dev.example.bridge");
        assert_eq!(report["params"]["viewId"], "main");
        assert!(
            report["params"]["instanceId"]
                .as_str()
                .is_some_and(|s| !s.is_empty())
        );
        assert!(
            report["out"][0]["err"]
                .as_str()
                .unwrap()
                .contains("unknown_method")
        );
        assert!(
            report["out"][1]["err"]
                .as_str()
                .unwrap()
                .contains("invalid_params")
        );
        assert!(
            report["out"][2]["err"]
                .as_str()
                .unwrap()
                .contains("invalid_params")
        );
        assert!(report["out"][3]["err"].as_str().unwrap().contains("denied"));
        assert_eq!(report["out"][4]["ok"], true);
        assert_eq!(report["out"][4]["data"]["seq"], 0);
        assert_eq!(report["out"][4]["data"]["result"]["echo"]["count"], 42);
        assert!(invoked.load(Ordering::SeqCst));

        // Closing the view makes subsequent calls fail step 1 (`closed`) without reaching the worker.
        drop(guard);
        let (_engine2, mut rx2) = start_test_engine(
            r#"
            import { host } from "nsh";
            host.call("plugin.call", { method: "echo", params: { count: 1 } })
              .then(v => host.call("test.report", { ok: true, v }))
              .catch(e => host.call("test.report", { ok: false, err: String(e?.message ?? e) }));
            "#,
            &channel,
        );
        let after_close = tokio::time::timeout(std::time::Duration::from_secs(5), rx2.recv())
            .await
            .expect("closed report timeout")
            .expect("closed report payload");
        assert_eq!(after_close["ok"], false);
        assert!(after_close["err"].as_str().unwrap().contains("closed"));
    }

    async fn recv_json(rx: &mut mpsc::UnboundedReceiver<JsonValue>) -> JsonValue {
        tokio::time::timeout(std::time::Duration::from_secs(5), rx.recv())
            .await
            .expect("bridge test message timeout")
            .expect("bridge test message")
    }

    #[tokio::test]
    async fn concurrency_limit_and_view_close_cancels_in_flight_calls() {
        let gate = Arc::new(Notify::new());
        let gate_clone = Arc::clone(&gate);
        let cancelled_count = Arc::new(AtomicU64::new(0));
        let cancelled_counter = Arc::clone(&cancelled_count);
        let started_count = Arc::new(AtomicU64::new(0));
        let started_notify = Arc::new(Notify::new());
        let started_clone = Arc::clone(&started_count);
        let started_notify_clone = Arc::clone(&started_notify);

        let registry = Arc::new(PluginViewRegistry::with_runner(Arc::new(
            move |_plugin, _method, _params, cancel| {
                let gate = Arc::clone(&gate_clone);
                let counter = Arc::clone(&cancelled_counter);
                let started = Arc::clone(&started_clone);
                let notify = Arc::clone(&started_notify_clone);
                Box::pin(async move {
                    let limit = u64::try_from(MAX_CONCURRENT_VIEW_CALLS).unwrap_or(16);
                    if started.fetch_add(1, Ordering::SeqCst) + 1 == limit {
                        notify.notify_waiters();
                    }
                    let watch = cancel.clone();
                    let watch_counter = Arc::clone(&counter);
                    tokio::spawn(async move {
                        watch.cancelled().await;
                        watch_counter.fetch_add(1, Ordering::SeqCst);
                    });
                    tokio::select! {
                        () = cancel.cancelled() => Err(Error::Cancelled),
                        () = gate.notified() => Ok(json!({ "done": true })),
                    }
                })
            },
        )));

        let manifest = test_manifest(&json!([{ "id": "slow" }]), &[]);
        let channel = HostChannel::new();
        let guard = registry.configure_channel(Arc::clone(&manifest), "main", &channel);

        let (_engine, mut rx) = start_test_engine(
            r#"
            import { host } from "nsh";
            const inflight = [];
            for (let i = 0; i < 16; i += 1) {
              inflight.push(
                host.call("plugin.call", { method: "slow" })
                  .then(() => ({ ok: true }))
                  .catch(e => ({ ok: false, err: String(e?.message ?? e) }))
              );
            }
            host.on("test.probe17", async () => {
              try {
                await host.call("plugin.call", { method: "slow" });
                await host.call("test.report", { stage: "17", ok: true });
              } catch (e) {
                await host.call("test.report", { stage: "17", ok: false, err: String(e?.message ?? e) });
              }
              const settled = await Promise.all(inflight);
              await host.call("test.report", { stage: "inflight", settled });
            });
            "#,
            &channel,
        );

        tokio::time::timeout(std::time::Duration::from_secs(5), started_notify.notified())
            .await
            .expect("16 calls should start");
        channel.send("test.probe17", json!({})).unwrap();

        let probe17 = recv_json(&mut rx).await;
        assert_eq!(probe17["stage"], "17");
        assert!(probe17["err"].as_str().unwrap().contains("busy"));

        drop(guard);
        let settled = recv_json(&mut rx).await;
        assert_eq!(settled["stage"], "inflight");
        let list = settled["settled"].as_array().unwrap();
        assert_eq!(list.len(), 16);
        assert!(
            list.iter()
                .all(|item| item["err"].as_str().is_some_and(|e| e.contains("closed")))
        );
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        assert_eq!(cancelled_count.load(Ordering::SeqCst), 16);

        // Next View opening reuses freed concurrency permits cleanly.
        let next_channel = HostChannel::new();
        let _next_guard = registry.configure_channel(manifest, "main", &next_channel);
        let (_engine2, mut rx2) = start_test_engine(
            r#"
            import { host } from "nsh";
            host.call("plugin.call", { method: "slow" })
              .then(v => host.call("test.report", { ok: true, v }))
              .catch(e => host.call("test.report", { ok: false, err: String(e?.message ?? e) }));
            "#,
            &next_channel,
        );
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        gate.notify_waiters();
        let recovered = recv_json(&mut rx2).await;
        assert_eq!(
            recovered["ok"], true,
            "permits must be freed after close: {recovered:?}"
        );
    }

    #[tokio::test]
    async fn sub_filters_events_advances_seq_and_enforces_open_url_and_payload_limits() {
        let big = "x".repeat(MAX_BRIDGE_PAYLOAD_BYTES + 32);
        let big_clone = big.clone();
        let registry = Arc::new(PluginViewRegistry::with_runner(Arc::new(
            move |_plugin, method, _params, _cancel| {
                let huge = big_clone.clone();
                Box::pin(async move {
                    if method == "huge" {
                        Ok(json!({ "blob": huge }))
                    } else {
                        Ok(json!({ "ok": true }))
                    }
                })
            },
        )));

        let opened_urls = Arc::new(Mutex::new(Vec::<String>::new()));
        let opened_clone = Arc::clone(&opened_urls);
        registry.set_url_opener(Arc::new(move |url| {
            opened_clone.lock().push(url.to_owned());
            Ok(())
        }));

        let manifest = test_manifest(
            &json!([{ "id": "small" }, { "id": "huge" }]),
            &["allowed.example.com"],
        );
        let channel = HostChannel::new();
        let _guard = registry.configure_channel(manifest, "main", &channel);

        let (_engine, mut rx) = start_test_engine(
            r#"
            import { host } from "nsh";
            const seen = [];
            host.on("plugin.event", ev => seen.push(ev));
            host.on("test.triggerEmit", async () => {
              const small = await host.call("plugin.call", { method: "small" });
              let hugeErr = "";
              try {
                await host.call("plugin.call", { method: "huge" });
              } catch (e) {
                hugeErr = String(e?.message ?? e);
              }
              let schemeErr = "";
              try {
                await host.call("plugin.openUrl", { url: "file:///etc/passwd" });
              } catch (e) {
                schemeErr = String(e?.message ?? e);
              }
              let hostErr = "";
              try {
                await host.call("plugin.openUrl", { url: "https://other.example.com" });
              } catch (e) {
                hostErr = String(e?.message ?? e);
              }
              await host.call("plugin.openUrl", { url: "https://allowed.example.com/auth" });
              await host.call("test.report", { seen, small, hugeErr, schemeErr, hostErr });
            });
            (async () => {
              await host.call("plugin.sub", { events: ["accounts.changed"] });
              await host.call("test.report", { subReady: true });
            })();
            "#,
            &channel,
        );

        let sub_ready = recv_json(&mut rx).await;
        assert_eq!(sub_ready["subReady"], true);

        registry
            .emit(
                "dev.example.bridge",
                "unsubscribed.event",
                &json!({ "n": 0 }),
            )
            .unwrap();
        assert_eq!(registry.current_seq("dev.example.bridge"), 0);

        registry
            .emit("dev.example.bridge", "accounts.changed", &json!({ "n": 2 }))
            .unwrap();
        assert_eq!(registry.current_seq("dev.example.bridge"), 1);

        channel.send("test.triggerEmit", json!({})).unwrap();
        let report = recv_json(&mut rx).await;

        let seen = report["seen"].as_array().unwrap();
        assert_eq!(seen.len(), 1);
        assert_eq!(seen[0]["event"], "accounts.changed");
        assert_eq!(seen[0]["seq"], 1);
        assert_eq!(seen[0]["payload"]["n"], 2);
        assert_eq!(report["small"]["seq"], 1);
        assert!(
            report["hugeErr"]
                .as_str()
                .unwrap()
                .contains("payload_too_large")
        );
        assert!(report["schemeErr"].as_str().unwrap().contains("denied"));
        assert!(report["hostErr"].as_str().unwrap().contains("denied"));
        assert_eq!(
            opened_urls.lock().as_slice(),
            &["https://allowed.example.com/auth"]
        );
    }
}
