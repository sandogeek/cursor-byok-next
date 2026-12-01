//! Bridges live `QuickJS` UI VM sessions to their owning plugin manifest,
//! validated declarative UI frame stream, worker runtime, and monotonic event seq.

use std::{
    collections::{HashMap, HashSet, VecDeque},
    future::Future,
    pin::Pin,
    sync::{
        Arc, OnceLock,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc as std_mpsc,
    },
    time::Instant,
};

use parking_lot::{Mutex, RwLock};
use serde_json::{Value as JsonValue, json};
use tokio::{
    runtime::{Handle, Runtime},
    sync::{Mutex as AsyncMutex, Notify, OwnedSemaphorePermit, Semaphore},
};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use super::{
    protocol::{FrameOutcome, ValidatedViewState},
    vm::{UiVmHandle, VmCallbacks, VmInbound, spawn_ui_vm},
};
use crate::plugins::{Error, Result, manifest::PluginManifest};

pub(crate) const MAX_BRIDGE_PAYLOAD_BYTES: usize = 1024 * 1024;
/// Per-session outbound UI frame queue byte budget (16x `MAX_TREE_BYTES`).
/// Bounds unconsumed Rust heap accumulation when the frontend stalls or stops polling.
pub(crate) const MAX_OUTBOUND_QUEUE_BYTES: usize = 4 * 1024 * 1024;
const POLL_BATCH_LIMIT: usize = 64;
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
/// The host-side business bridge a plugin View may reach: one plugin id, one
/// operation name (`snapshot` / `submit` / `remove` / `refresh`), one params
/// object. The host resolves the plugin from the session, so the request
/// cannot name another plugin.
pub(crate) type ViewBusinessFn = Arc<
    dyn Fn(String, String, JsonValue, CancellationToken) -> BoxFuture<'static, Result<JsonValue>>
        + Send
        + Sync,
>;
pub(crate) type UrlOpenerFn = Arc<dyn Fn(&str) -> Result<()> + Send + Sync>;

enum PushOutcome {
    Enqueued,
    Closed,
    Overflowed,
}

struct OutboundQueueState {
    frames: VecDeque<String>,
    queued_bytes: usize,
    max_bytes: usize,
    closed: bool,
}

struct OutboundQueue {
    state: Mutex<OutboundQueueState>,
    poll_lock: AsyncMutex<()>,
    notify: Notify,
}

impl OutboundQueue {
    fn new(max_bytes: usize) -> Self {
        Self {
            state: Mutex::new(OutboundQueueState {
                frames: VecDeque::new(),
                queued_bytes: 0,
                max_bytes,
                closed: false,
            }),
            poll_lock: AsyncMutex::new(()),
            notify: Notify::new(),
        }
    }

    fn push(&self, frame: String) -> PushOutcome {
        let outcome = {
            let mut state = self.state.lock();
            if state.closed {
                return PushOutcome::Closed;
            }
            if state.queued_bytes.saturating_add(frame.len()) > state.max_bytes {
                // Drop queued frames instead of evicting the oldest patch so the frontend
                // never applies subsequent patches against a missing `baseRev` baseline.
                state.frames.clear();
                let err_frame = overflow_error_frame();
                state.queued_bytes = err_frame.len();
                state.frames.push_back(err_frame);
                state.closed = true;
                PushOutcome::Overflowed
            } else {
                state.queued_bytes += frame.len();
                state.frames.push_back(frame);
                PushOutcome::Enqueued
            }
        };
        self.notify.notify_waiters();
        outcome
    }

    fn close(&self) {
        {
            let mut state = self.state.lock();
            state.frames.clear();
            state.queued_bytes = 0;
            state.closed = true;
        }
        self.notify.notify_waiters();
    }

    async fn pop_batch(&self) -> Vec<String> {
        let _poll_guard = self.poll_lock.lock().await;
        loop {
            let notified = self.notify.notified();
            tokio::pin!(notified);
            {
                let mut state = self.state.lock();
                if !state.frames.is_empty() {
                    let count = state.frames.len().min(POLL_BATCH_LIMIT);
                    let mut batch = Vec::with_capacity(count);
                    let mut drained_bytes = 0_usize;
                    for frame in state.frames.drain(..count) {
                        drained_bytes += frame.len();
                        batch.push(frame);
                    }
                    state.queued_bytes = state.queued_bytes.saturating_sub(drained_bytes);
                    return batch;
                }
                if state.closed {
                    return Vec::new();
                }
                // Register before releasing `state` so no concurrent `push`/`close` wakeup is missed.
                notified.as_mut().enable();
            }
            notified.await;
        }
    }

    #[cfg(test)]
    fn queued_bytes(&self) -> usize {
        self.state.lock().queued_bytes
    }

    #[cfg(test)]
    fn is_closed(&self) -> bool {
        self.state.lock().closed
    }
}

fn overflow_error_frame() -> String {
    json!({
        "type": "error",
        "message": "outbound_overflow: plugin view frame queue exceeded 4 MiB budget",
        "fatal": true,
    })
    .to_string()
}

fn abort_session_on_overflow(
    plugin_id: &str,
    view_id: &str,
    cancel: &CancellationToken,
    vm_force_stop: &AtomicBool,
    vm_tx: Option<&std_mpsc::Sender<VmInbound>>,
) {
    tracing::warn!(
        target: "plugin_bridge",
        plugin_id = %plugin_id,
        view_id = %view_id,
        budget_bytes = MAX_OUTBOUND_QUEUE_BYTES,
        "plugin view outbound queue exceeded byte budget; closing session"
    );
    cancel.cancel();
    vm_force_stop.store(true, Ordering::Release);
    if let Some(tx) = vm_tx {
        let _ = tx.send(VmInbound::Close {
            view_id: view_id.to_owned(),
        });
    }
}

struct ActiveViewSession {
    session_id: String,
    view_id: String,
    subscriptions: Arc<Mutex<HashSet<String>>>,
    cancel: CancellationToken,
    outbound: Arc<OutboundQueue>,
    validated: Arc<Mutex<ValidatedViewState>>,
    vm: Option<UiVmHandle>,
    vm_force_stop: Arc<AtomicBool>,
}

impl ActiveViewSession {
    fn close(&mut self) {
        self.cancel.cancel();
        self.outbound.close();
        if let Some(vm) = &self.vm {
            vm.close(&self.view_id);
        }
    }
}

struct PluginBridgeState {
    seq: Arc<AtomicU64>,
    semaphore: Arc<Semaphore>,
    active: Option<ActiveViewSession>,
    url_limiter: Arc<Mutex<UrlLimiter>>,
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
            url_limiter: Arc::new(Mutex::new(UrlLimiter::new())),
        }
    }
}

#[cfg(test)]
type CloseSessionFn = Box<dyn FnOnce(&str) + Send>;

#[cfg(test)]
pub(crate) struct ViewSessionGuard {
    session_id: String,
    close: Option<CloseSessionFn>,
}

#[cfg(test)]
impl ViewSessionGuard {
    pub(crate) fn session_id(&self) -> &str {
        &self.session_id
    }
}

#[cfg(test)]
impl Drop for ViewSessionGuard {
    fn drop(&mut self) {
        if let Some(close) = self.close.take() {
            close(&self.session_id);
        }
    }
}

/// Owns active `QuickJS` UI VM sessions, monotonic notification sequence,
/// single active View slot per plugin, concurrency semaphore, and URL policy.
pub(crate) struct PluginViewRegistry {
    handle: OnceLock<Handle>,
    states: Mutex<HashMap<String, PluginBridgeState>>,
    session_index: Mutex<HashMap<String, String>>,
    manifests: RwLock<HashMap<String, Arc<PluginManifest>>>,
    runner: ViewCommandFn,
    business: ViewBusinessFn,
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
    #[cfg(test)]
    pub(crate) fn with_runner(runner: ViewCommandFn) -> Self {
        let unavailable: ViewBusinessFn = Arc::new(|_plugin, _operation, _params, _cancel| {
            Box::pin(async {
                Err(Error::NotFound(
                    "business: this view host has no business bridge".into(),
                ))
            })
        });
        Self::with_business(runner, unavailable)
    }

    /// Builds the registry the app uses: the plugin worker path and its
    /// session-scoped business path, both resolved from the owning host.
    pub(crate) fn new(runner: ViewCommandFn, business: ViewBusinessFn) -> Self {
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
            session_index: Mutex::new(HashMap::new()),
            manifests: RwLock::new(HashMap::new()),
            runner,
            business,
            url_opener: RwLock::new(system_open),
        }
    }

    #[cfg(test)]
    pub(crate) fn with_business(runner: ViewCommandFn, business: ViewBusinessFn) -> Self {
        Self::new(runner, business)
    }

    pub(crate) fn register_manifest(&self, manifest: Arc<PluginManifest>) {
        self.manifests.write().insert(manifest.id.clone(), manifest);
    }

    pub(crate) fn unregister_manifest(&self, plugin_id: &str) {
        self.manifests.write().remove(plugin_id);
    }

    pub(crate) fn open_session(
        self: &Arc<Self>,
        plugin_id: &str,
        view_id: &str,
        code: String,
        appearance: &str,
        locale: &str,
    ) -> Result<String> {
        let manifest = self
            .manifests
            .read()
            .get(plugin_id)
            .cloned()
            .ok_or_else(|| Error::NotFound(format!("plugin manifest {plugin_id}")))?;
        if !manifest.ui_views().iter().any(|view| view.id == view_id) {
            return Err(Error::NotFound(format!(
                "plugin view {plugin_id}/{view_id}"
            )));
        }
        self.start_session(manifest, view_id, code, appearance, locale)
    }

    pub(crate) fn start_session(
        self: &Arc<Self>,
        manifest: Arc<PluginManifest>,
        view_id: &str,
        code: String,
        appearance: &str,
        locale: &str,
    ) -> Result<String> {
        let plugin_id = manifest.id.clone();
        let session_id = Uuid::new_v4().to_string();
        let cancel = CancellationToken::new();
        let vm_force_stop = Arc::new(AtomicBool::new(false));
        let subscriptions = Arc::new(Mutex::new(HashSet::new()));
        let outbound = Arc::new(OutboundQueue::new(MAX_OUTBOUND_QUEUE_BYTES));
        let validated = Arc::new(Mutex::new(ValidatedViewState::new(view_id.to_owned())));

        let mut previous_to_drop: Option<ActiveViewSession> = None;
        let (seq, semaphore, url_limiter) = {
            let mut states = self.states.lock();
            let state = states
                .entry(plugin_id.clone())
                .or_insert_with(PluginBridgeState::new);
            if let Some(mut previous) = state.active.take() {
                self.session_index.lock().remove(&previous.session_id);
                previous.close();
                previous_to_drop = Some(previous);
            }
            (
                Arc::clone(&state.seq),
                Arc::clone(&state.semaphore),
                Arc::clone(&state.url_limiter),
            )
        };
        self.retire_session(previous_to_drop);

        let context = BridgeContext {
            runtime: self.runtime_handle(),
            runner: self.runner(),
            business: Arc::clone(&self.business),
            url_opener: self.url_opener(),
            url_limiter,
            vm_tx: Arc::new(OnceLock::new()),
            vm_force_stop: Arc::clone(&vm_force_stop),
            manifest,
            view_id: view_id.to_owned(),
            seq,
            semaphore,
            subscriptions: Arc::clone(&subscriptions),
            cancel: cancel.clone(),
            outbound: Arc::clone(&outbound),
            validated: Arc::clone(&validated),
        };

        let params_json = json!({
            "pluginId": plugin_id,
            "viewId": view_id,
            "instanceId": session_id,
            "appearance": appearance,
            "locale": locale,
        })
        .to_string();

        let vm_handle = spawn_ui_vm(
            code,
            params_json,
            make_callbacks(&context),
            Arc::clone(&vm_force_stop),
        )?;
        let _ = context.vm_tx.set(vm_handle.clone_sender());

        self.session_index
            .lock()
            .insert(session_id.clone(), plugin_id.clone());
        self.states
            .lock()
            .entry(plugin_id)
            .or_insert_with(PluginBridgeState::new)
            .active = Some(ActiveViewSession {
            session_id: session_id.clone(),
            view_id: view_id.to_owned(),
            subscriptions,
            cancel,
            outbound,
            validated,
            vm: Some(vm_handle),
            vm_force_stop,
        });

        Ok(session_id)
    }

    pub(crate) async fn poll_session(&self, session_id: &str) -> Vec<String> {
        let outbound = {
            let plugin_id = self.session_index.lock().get(session_id).cloned();
            let Some(plugin_id) = plugin_id else {
                return Vec::new();
            };
            let states = self.states.lock();
            states
                .get(&plugin_id)
                .and_then(|state| state.active.as_ref())
                .filter(|active| active.session_id == session_id)
                .map(|active| Arc::clone(&active.outbound))
        };
        let Some(outbound) = outbound else {
            return Vec::new();
        };

        let batch = outbound.pop_batch().await;
        if batch.is_empty() {
            self.close_session(session_id);
        }
        batch
    }

    pub(crate) fn dispatch_view_event(
        &self,
        session_id: &str,
        rev: u64,
        node_id: &str,
        handler_id: &str,
        data: &JsonValue,
    ) {
        let Some(plugin_id) = self.session_index.lock().get(session_id).cloned() else {
            return;
        };
        let states = self.states.lock();
        let Some(active) = states.get(&plugin_id).and_then(|s| s.active.as_ref()) else {
            return;
        };
        if active.session_id != session_id || active.cancel.is_cancelled() {
            return;
        }
        if !active
            .validated
            .lock()
            .validate_event(rev, node_id, handler_id)
        {
            return;
        }
        // `handlerId` is the SDK token from `events`, not the host event name; the SDK
        // rejects a value that is not bound in its current tree (a host `rev` that still
        // trails the VM's revision is accepted, the binding alone authorizes the event).
        let frame = json!({
            "type": "ui.event",
            "viewId": active.view_id,
            "rev": rev,
            "nodeId": node_id,
            "handlerId": handler_id,
            "data": data,
        })
        .to_string();
        if let Some(vm) = &active.vm {
            vm.send(VmInbound::Frame(frame));
        }
    }

    pub(crate) fn request_resync(&self, session_id: &str) {
        let Some(plugin_id) = self.session_index.lock().get(session_id).cloned() else {
            return;
        };
        let states = self.states.lock();
        let Some(active) = states.get(&plugin_id).and_then(|s| s.active.as_ref()) else {
            return;
        };
        if active.session_id != session_id || active.cancel.is_cancelled() {
            return;
        }
        let outcome = active.validated.lock().request_frontend_resync();
        if let FrameOutcome::Resync {
            expected_rev,
            message,
            fatal,
        } = outcome
        {
            if fatal {
                let err_frame = json!({
                    "type": "error",
                    "message": message,
                    "fatal": true,
                })
                .to_string();
                if matches!(active.outbound.push(err_frame), PushOutcome::Overflowed) {
                    let vm_tx = active.vm.as_ref().map(UiVmHandle::clone_sender);
                    abort_session_on_overflow(
                        &plugin_id,
                        &active.view_id,
                        &active.cancel,
                        &active.vm_force_stop,
                        vm_tx.as_ref(),
                    );
                }
                return;
            }
            let resync_frame = json!({
                "type": "ui.resync",
                "viewId": active.view_id,
                "expectedRev": expected_rev,
            })
            .to_string();
            if let Some(vm) = &active.vm {
                vm.send(VmInbound::Frame(resync_frame));
            }
        }
    }

    pub(crate) fn set_view_env(&self, session_id: &str, appearance: &str, locale: &str) {
        let Some(plugin_id) = self.session_index.lock().get(session_id).cloned() else {
            return;
        };
        let states = self.states.lock();
        let Some(active) = states.get(&plugin_id).and_then(|s| s.active.as_ref()) else {
            return;
        };
        if active.session_id != session_id || active.cancel.is_cancelled() {
            return;
        }
        let frame = json!({
            "type": "plugin.env",
            "appearance": appearance,
            "locale": locale,
        })
        .to_string();
        if let Some(vm) = &active.vm {
            vm.send(VmInbound::Frame(frame));
        }
    }

    pub(crate) fn close_session(&self, session_id: &str) {
        let Some(plugin_id) = self.session_index.lock().remove(session_id) else {
            return;
        };
        let mut to_close: Option<ActiveViewSession> = None;
        {
            let mut states = self.states.lock();
            if let Some(state) = states.get_mut(&plugin_id)
                && state
                    .active
                    .as_ref()
                    .is_some_and(|active| active.session_id == session_id)
                && let Some(mut active) = state.active.take()
            {
                active.close();
                to_close = Some(active);
            }
        }
        self.retire_session(to_close);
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
            "type": "plugin.event",
            "event": event,
            "seq": next_seq,
            "payload": payload,
        })
        .to_string();
        if let Some(vm) = &active.vm {
            vm.send(VmInbound::Frame(frame));
        }
        Ok(())
    }

    /// Pushes the current business snapshot to a plugin's active View when it
    /// subscribed to `resources.changed`; the View applies the newest one.
    pub(crate) fn emit_view_snapshot(&self, plugin_id: &str, payload: &JsonValue) -> Result<()> {
        self.emit(plugin_id, "resources.changed", payload)
    }

    /// Cancels and closes any active View for `plugin_id` (e.g. during uninstall or update).
    pub(crate) fn close_plugin(&self, plugin_id: &str) {
        let mut to_close: Option<ActiveViewSession> = None;
        {
            let mut states = self.states.lock();
            if let Some(state) = states.get_mut(plugin_id)
                && let Some(mut active) = state.active.take()
            {
                self.session_index.lock().remove(&active.session_id);
                active.close();
                to_close = Some(active);
            }
        }
        self.retire_session(to_close);
    }

    #[cfg(test)]
    pub(crate) fn current_seq(&self, plugin_id: &str) -> u64 {
        self.states
            .lock()
            .get(plugin_id)
            .map_or(0, |state| state.seq.load(Ordering::SeqCst))
    }

    #[cfg(test)]
    pub(crate) fn current_rev(&self, session_id: &str) -> u64 {
        let Some(plugin_id) = self.session_index.lock().get(session_id).cloned() else {
            return 0;
        };
        let states = self.states.lock();
        states
            .get(&plugin_id)
            .and_then(|s| s.active.as_ref())
            .filter(|a| a.session_id == session_id)
            .map_or(0, |a| a.validated.lock().current_rev())
    }

    #[cfg(test)]
    pub(crate) fn outbound_queued_bytes(&self, session_id: &str) -> usize {
        let Some(plugin_id) = self.session_index.lock().get(session_id).cloned() else {
            return 0;
        };
        let states = self.states.lock();
        states
            .get(&plugin_id)
            .and_then(|s| s.active.as_ref())
            .filter(|a| a.session_id == session_id)
            .map_or(0, |a| a.outbound.queued_bytes())
    }

    #[cfg(test)]
    pub(crate) fn is_session_ended(&self, session_id: &str) -> bool {
        let Some(plugin_id) = self.session_index.lock().get(session_id).cloned() else {
            return true;
        };
        let states = self.states.lock();
        states
            .get(&plugin_id)
            .and_then(|s| s.active.as_ref())
            .filter(|a| a.session_id == session_id)
            .is_none_or(|a| a.cancel.is_cancelled() && a.outbound.is_closed())
    }

    #[cfg(test)]
    pub(crate) fn open_session_guard(
        self: &Arc<Self>,
        manifest: Arc<PluginManifest>,
        view_id: &str,
        code: String,
    ) -> Result<ViewSessionGuard> {
        let session_id = self.start_session(manifest, view_id, code, "light", "en-US")?;
        let registry = Arc::clone(self);
        Ok(ViewSessionGuard {
            session_id,
            close: Some(Box::new(move |id| registry.close_session(id))),
        })
    }

    fn retire_session(&self, session: Option<ActiveViewSession>) {
        let Some(session) = session else {
            return;
        };
        if Handle::try_current().is_ok() {
            drop(session);
        } else {
            self.runtime_handle().spawn_blocking(move || drop(session));
        }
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

    fn runner(&self) -> ViewCommandFn {
        Arc::clone(&self.runner)
    }

    fn url_opener(&self) -> UrlOpenerFn {
        Arc::clone(&self.url_opener.read())
    }
}

#[derive(Clone)]
struct BridgeContext {
    runtime: Handle,
    runner: ViewCommandFn,
    business: ViewBusinessFn,
    url_opener: UrlOpenerFn,
    url_limiter: Arc<Mutex<UrlLimiter>>,
    vm_tx: Arc<OnceLock<std_mpsc::Sender<VmInbound>>>,
    vm_force_stop: Arc<AtomicBool>,
    manifest: Arc<PluginManifest>,
    view_id: String,
    seq: Arc<AtomicU64>,
    semaphore: Arc<Semaphore>,
    subscriptions: Arc<Mutex<HashSet<String>>>,
    cancel: CancellationToken,
    outbound: Arc<OutboundQueue>,
    validated: Arc<Mutex<ValidatedViewState>>,
}

impl BridgeContext {
    fn push_host(&self, frame: String) {
        if self.cancel.is_cancelled() {
            return;
        }
        if matches!(self.outbound.push(frame), PushOutcome::Overflowed) {
            abort_session_on_overflow(
                &self.manifest.id,
                &self.view_id,
                &self.cancel,
                &self.vm_force_stop,
                self.vm_tx.get(),
            );
        }
    }
}

fn make_callbacks(ctx: &BridgeContext) -> VmCallbacks {
    let ready_ctx = ctx.clone();
    let on_ready = Arc::new(move || {
        ready_ctx.push_host(json!({ "type": "ready" }).to_string());
    });

    let err_ctx = ctx.clone();
    let on_error = Arc::new(move |message: String, fatal: bool| {
        err_ctx.push_host(
            json!({
                "type": "error",
                "message": sanitize_bridge_message(&message),
                "fatal": fatal,
            })
            .to_string(),
        );
    });

    let ui_ctx = ctx.clone();
    let send_ui = Arc::new(move |raw_json: String| {
        let outcome = ui_ctx.validated.lock().validate_and_apply(&raw_json);
        match outcome {
            FrameOutcome::Forward(frame) => {
                ui_ctx.push_host(frame);
            }
            FrameOutcome::Resync {
                expected_rev,
                message,
                fatal,
            } => {
                tracing::warn!(
                    target: "plugin_bridge",
                    plugin_id = %ui_ctx.manifest.id,
                    view_id = %ui_ctx.view_id,
                    expected_rev,
                    reason = %message,
                    "plugin view frame rejected; requesting resync"
                );
                let resync_frame = json!({
                    "type": "ui.resync",
                    "viewId": ui_ctx.view_id,
                    "expectedRev": expected_rev,
                })
                .to_string();
                if !ui_ctx.cancel.is_cancelled()
                    && let Some(vm_tx) = ui_ctx.vm_tx.get()
                {
                    let _ = vm_tx.send(VmInbound::Frame(resync_frame));
                }
                if fatal {
                    ui_ctx.push_host(
                        json!({
                            "type": "error",
                            "message": message,
                            "fatal": true,
                        })
                        .to_string(),
                    );
                }
            }
        }
    });

    let host_ctx = ctx.clone();
    let call_host = Arc::new(
        move |id: u64,
              method: String,
              payload_json: String,
              reply_to: std_mpsc::Sender<VmInbound>| {
            handle_vm_call(&host_ctx, id, &method, &payload_json, &reply_to);
        },
    );

    VmCallbacks {
        on_ready,
        on_error,
        send_ui,
        call_host,
    }
}

fn reply_ok(reply_to: &std_mpsc::Sender<VmInbound>, id: u64, value: &JsonValue) {
    let payload = match serde_json::to_string(value) {
        Ok(json) => Ok(json),
        Err(error) => Err(format!("protocol: invalid plugin result: {error}")),
    };
    let _ = reply_to.send(VmInbound::CallReply {
        id,
        result: payload,
    });
}

fn reply_err(reply_to: &std_mpsc::Sender<VmInbound>, id: u64, message: impl Into<String>) {
    let _ = reply_to.send(VmInbound::CallReply {
        id,
        result: Err(message.into()),
    });
}

fn handle_vm_call(
    ctx: &BridgeContext,
    id: u64,
    method: &str,
    payload_json: &str,
    reply_to: &std_mpsc::Sender<VmInbound>,
) {
    if ctx.cancel.is_cancelled() {
        reply_err(reply_to, id, "closed: plugin view is no longer active");
        return;
    }
    if payload_json.len() > MAX_BRIDGE_PAYLOAD_BYTES {
        reply_err(
            reply_to,
            id,
            "payload_too_large: request exceeds 1 MiB limit",
        );
        return;
    }
    let payload: JsonValue = match serde_json::from_str(payload_json) {
        Ok(value) => value,
        Err(error) => {
            reply_err(
                reply_to,
                id,
                format!("invalid_params: invalid bridge JSON: {error}"),
            );
            return;
        }
    };
    if payload_exceeds_limit(&payload) {
        reply_err(
            reply_to,
            id,
            "payload_too_large: request exceeds 1 MiB limit",
        );
        return;
    }

    match method {
        "plugin.call" => handle_plugin_call(ctx, id, &payload, reply_to),
        "plugin.business" => handle_plugin_business(ctx, id, &payload, reply_to),
        "plugin.sub" => handle_plugin_sub(ctx, id, &payload, reply_to),
        "plugin.openUrl" => handle_open_url(ctx, id, &payload, reply_to),
        _ => reply_err(
            reply_to,
            id,
            format!("denied: bridge method '{method}' is not permitted"),
        ),
    }
}

fn handle_plugin_call(
    ctx: &BridgeContext,
    id: u64,
    payload: &JsonValue,
    reply_to: &std_mpsc::Sender<VmInbound>,
) {
    let Some(obj) = payload.as_object() else {
        reply_err(
            reply_to,
            id,
            "invalid_params: plugin.call payload must be a JSON object",
        );
        return;
    };
    for key in obj.keys() {
        if key != "method" && key != "params" {
            reply_err(
                reply_to,
                id,
                format!("invalid_params: unexpected plugin.call field '{key}'"),
            );
            return;
        }
    }
    let Some(method) = obj.get("method").and_then(JsonValue::as_str) else {
        reply_err(reply_to, id, "invalid_params: missing string 'method'");
        return;
    };
    let params = obj.get("params").cloned().unwrap_or(JsonValue::Null);

    let validated = match ctx.manifest.validate_method_call(method, &params) {
        Ok(validated) => validated,
        Err(error) => {
            reply_err(reply_to, id, format_bridge_error(&error));
            return;
        }
    };

    let Ok(permit) = Arc::clone(&ctx.semaphore).try_acquire_owned() else {
        reply_err(reply_to, id, "busy: concurrent plugin call limit reached");
        return;
    };

    let task = CallTask {
        id,
        reply_to: reply_to.clone(),
        permit,
        runner: Arc::clone(&ctx.runner),
        plugin_id: ctx.manifest.id.clone(),
        view_id: ctx.view_id.clone(),
        method_name: method.to_owned(),
        params,
        seq0: ctx.seq.load(Ordering::SeqCst),
        timeout: validated.timeout,
        session_cancel: ctx.cancel.clone(),
    };
    ctx.runtime.spawn(execute_call_task(task));
}

struct CallTask {
    id: u64,
    reply_to: std_mpsc::Sender<VmInbound>,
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
        id,
        reply_to,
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
            reply_err(&reply_to, id, "closed: plugin view was closed or replaced");
        }
        outcome = tokio::time::timeout(timeout, future) => {
            drop(permit);
            if session_cancel.is_cancelled() {
                status = "closed";
                reply_err(&reply_to, id, "closed: plugin view was closed or replaced");
            } else {
                match outcome {
                    Ok(Ok(result)) => {
                        match serde_json::to_vec(&result) {
                            Ok(bytes) if bytes.len() <= MAX_BRIDGE_PAYLOAD_BYTES => {
                                status = "ok";
                                reply_ok(&reply_to, id, &json!({ "ok": true, "result": result, "seq": seq0 }));
                            }
                            Ok(_) => {
                                status = "payload_too_large";
                                reply_err(&reply_to, id, "payload_too_large: plugin response exceeds 1 MiB limit");
                            }
                            Err(error) => {
                                status = "error";
                                reply_err(&reply_to, id, format!("protocol: invalid plugin result: {error}"));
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
                        reply_err(&reply_to, id, format_bridge_error(&error));
                    }
                    Err(_) => {
                        call_cancel.cancel();
                        status = "timeout";
                        reply_err(&reply_to, id, "timeout: plugin method call timed out");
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

fn handle_plugin_sub(
    ctx: &BridgeContext,
    id: u64,
    payload: &JsonValue,
    reply_to: &std_mpsc::Sender<VmInbound>,
) {
    let Some(events_raw) = payload.get("events").and_then(JsonValue::as_array) else {
        reply_err(reply_to, id, "invalid_params: missing 'events' array");
        return;
    };
    if events_raw.len() > MAX_SUBSCRIPTIONS {
        reply_err(
            reply_to,
            id,
            "invalid_params: subscription limit is 64 events",
        );
        return;
    }
    let mut events = HashSet::with_capacity(events_raw.len());
    let mut list = Vec::with_capacity(events_raw.len());
    for item in events_raw {
        let Some(name) = item.as_str().filter(|value| !value.is_empty()) else {
            reply_err(
                reply_to,
                id,
                "invalid_params: subscription event names must be non-empty strings",
            );
            return;
        };
        if events.insert(name.to_owned()) {
            list.push(name.to_owned());
        }
    }
    *ctx.subscriptions.lock() = events;
    reply_ok(reply_to, id, &json!({ "ok": true, "events": list }));
}

fn handle_open_url(
    ctx: &BridgeContext,
    id: u64,
    payload: &JsonValue,
    reply_to: &std_mpsc::Sender<VmInbound>,
) {
    let Some(raw_url) = payload.get("url").and_then(JsonValue::as_str) else {
        reply_err(reply_to, id, "invalid_params: missing string 'url'");
        return;
    };
    let parsed = match url::Url::parse(raw_url) {
        Ok(url) => url,
        Err(error) => {
            reply_err(
                reply_to,
                id,
                format!("invalid_params: invalid url: {error}"),
            );
            return;
        }
    };
    if parsed.scheme() != "https" && parsed.scheme() != "http" {
        reply_err(
            reply_to,
            id,
            "denied: only http and https URLs may be opened",
        );
        return;
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        reply_err(reply_to, id, "denied: URL must not contain credentials");
        return;
    }
    let Some(host) = parsed.host_str().map(str::to_ascii_lowercase) else {
        reply_err(reply_to, id, "denied: URL has no host");
        return;
    };
    let allowed: HashSet<String> = ctx
        .manifest
        .network_hosts()
        .into_iter()
        .map(|entry| entry.to_ascii_lowercase())
        .collect();
    if !allowed.contains(&host) {
        reply_err(
            reply_to,
            id,
            format!("denied: host '{host}' is not allowed in permissions.network"),
        );
        return;
    }

    if !ctx.url_limiter.lock().allow() {
        reply_err(reply_to, id, "busy: openUrl rate limited");
        return;
    }

    let opener = Arc::clone(&ctx.url_opener);
    let owned_url = parsed.as_str().to_owned();
    let tx = reply_to.clone();
    ctx.runtime.spawn(async move {
        let outcome = tokio::task::spawn_blocking(move || opener(&owned_url)).await;
        match outcome {
            Ok(Ok(())) => reply_ok(&tx, id, &json!({ "ok": true })),
            Ok(Err(error)) => reply_err(&tx, id, format_bridge_error(&error)),
            Err(error) => reply_err(
                &tx,
                id,
                format!("runtime: failed to join URL opener task: {error}"),
            ),
        }
    });
}

fn payload_exceeds_limit(value: &JsonValue) -> bool {
    serde_json::to_vec(value).is_ok_and(|bytes| bytes.len() > MAX_BRIDGE_PAYLOAD_BYTES)
}

/// Checks one business-bridge payload, hands it to the host, and replies with
/// the operation result. Every stored snapshot change maps a single `seq`, so
/// a View can drop echoes it already applied.
fn handle_plugin_business(
    ctx: &BridgeContext,
    id: u64,
    payload: &JsonValue,
    reply_to: &std_mpsc::Sender<VmInbound>,
) {
    let JsonValue::Object(obj) = payload else {
        reply_err(
            reply_to,
            id,
            "invalid_params: business call payload must be a JSON object",
        );
        return;
    };
    let mut operation = None;
    let mut params = JsonValue::Null;
    for (key, value) in obj {
        if key == "operation" {
            let Some(name) = value.as_str() else {
                reply_err(
                    reply_to,
                    id,
                    "invalid_params: business 'operation' must be a string",
                );
                return;
            };
            operation = Some(name);
        } else if key == "params" {
            params = value.clone();
        } else {
            reply_err(
                reply_to,
                id,
                format!("invalid_params: unexpected business field '{key}'"),
            );
            return;
        }
    }
    let Some(operation) = operation else {
        reply_err(
            reply_to,
            id,
            "invalid_params: missing string 'operation' in business call",
        );
        return;
    };
    let Some(operation) = parse_business_operation(operation) else {
        reply_err(
            reply_to,
            id,
            format!("denied: business operation '{operation}' is not permitted"),
        );
        return;
    };
    if let Err(error) = validate_business_params(operation, &params) {
        reply_err(reply_to, id, format_bridge_error(&error));
        return;
    }

    let Some(permit) = reply_permit(ctx, reply_to, id) else {
        return;
    };
    let task = BusinessTask {
        id,
        reply_to: reply_to.clone(),
        permit,
        business: Arc::clone(&ctx.business),
        plugin_id: ctx.manifest.id.clone(),
        view_id: ctx.view_id.clone(),
        operation,
        params,
        seq: Arc::clone(&ctx.seq),
        session_cancel: ctx.cancel.clone(),
    };
    ctx.runtime.spawn(execute_business_task(task));
}

fn reply_permit(
    ctx: &BridgeContext,
    reply_to: &std_mpsc::Sender<VmInbound>,
    id: u64,
) -> Option<OwnedSemaphorePermit> {
    if let Ok(permit) = Arc::clone(&ctx.semaphore).try_acquire_owned() {
        return Some(permit);
    }
    reply_err(reply_to, id, "busy: concurrent plugin call limit reached");
    None
}

#[derive(Clone, Copy, Debug)]
enum BusinessOperation {
    Snapshot,
    Submit,
    Remove,
    Refresh,
}

impl BusinessOperation {
    const fn name(self) -> &'static str {
        match self {
            Self::Snapshot => "snapshot",
            Self::Submit => "submit",
            Self::Remove => "remove",
            Self::Refresh => "refresh",
        }
    }
}

fn parse_business_operation(raw: &str) -> Option<BusinessOperation> {
    match raw {
        "snapshot" => Some(BusinessOperation::Snapshot),
        "submit" => Some(BusinessOperation::Submit),
        "remove" => Some(BusinessOperation::Remove),
        "refresh" => Some(BusinessOperation::Refresh),
        _ => None,
    }
}

fn validate_business_params(operation: BusinessOperation, params: &JsonValue) -> Result<()> {
    match operation {
        BusinessOperation::Snapshot => match params {
            JsonValue::Null => Ok(()),
            JsonValue::Object(obj) if obj.is_empty() => Ok(()),
            _ => Err(Error::Config(
                "invalid_params: snapshot takes no parameters".into(),
            )),
        },
        BusinessOperation::Submit => {
            let Some(obj) = params.as_object() else {
                return Err(Error::Config(
                    "invalid_params: submit params must be a JSON object".into(),
                ));
            };
            expect_object_fields(obj, &["resourceType", "methodId", "values"])?;
            required_string_field(obj, "resourceType")?;
            required_string_field(obj, "methodId")?;
            let Some(values) = obj.get("values").and_then(JsonValue::as_object) else {
                return Err(Error::Config(
                    "invalid_params: submit 'values' must be a JSON object".into(),
                ));
            };
            if !values.iter().all(|(_key, value)| value.is_string()) {
                return Err(Error::Config(
                    "invalid_params: submit fields must be strings".into(),
                ));
            }
            Ok(())
        }
        BusinessOperation::Remove => {
            let Some(obj) = params.as_object() else {
                return Err(Error::Config(
                    "invalid_params: remove params must be a JSON object".into(),
                ));
            };
            expect_object_fields(obj, &["resourceType", "resourceId"])?;
            required_string_field(obj, "resourceType")?;
            required_string_field(obj, "resourceId")?;
            Ok(())
        }
        BusinessOperation::Refresh => {
            let Some(obj) = params.as_object() else {
                return Err(Error::Config(
                    "invalid_params: refresh params must be a JSON object".into(),
                ));
            };
            expect_object_fields(obj, &["providerId"])?;
            required_string_field(obj, "providerId")?;
            Ok(())
        }
    }
}

fn expect_object_fields(obj: &serde_json::Map<String, JsonValue>, allowed: &[&str]) -> Result<()> {
    if let Some(key) = obj.keys().find(|key| !allowed.contains(&key.as_str())) {
        return Err(leak_free(format!(
            "invalid_params: unexpected business field '{key}'"
        )));
    }
    Ok(())
}

fn required_string_field(obj: &serde_json::Map<String, JsonValue>, name: &str) -> Result<String> {
    match obj.get(name) {
        Some(JsonValue::String(value)) if !value.trim().is_empty() => Ok(value.clone()),
        Some(JsonValue::String(_)) => Err(leak_free(format!(
            "invalid_params: '{name}' must not be empty"
        ))),
        Some(_) => Err(leak_free(format!(
            "invalid_params: '{name}' must be a string"
        ))),
        None => Err(leak_free(format!("invalid_params: missing '{name}'"))),
    }
}

fn leak_free(message: String) -> Error {
    Error::Config(message)
}

struct BusinessTask {
    id: u64,
    reply_to: std_mpsc::Sender<VmInbound>,
    permit: OwnedSemaphorePermit,
    business: ViewBusinessFn,
    plugin_id: String,
    view_id: String,
    operation: BusinessOperation,
    params: JsonValue,
    seq: Arc<AtomicU64>,
    session_cancel: CancellationToken,
}

async fn execute_business_task(task: BusinessTask) {
    let BusinessTask {
        id,
        reply_to,
        permit,
        business,
        plugin_id,
        view_id,
        operation,
        params,
        seq,
        session_cancel,
    } = task;
    let started = Instant::now();
    let call_cancel = session_cancel.child_token();
    let future = business(
        plugin_id.clone(),
        operation.name().to_owned(),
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
            reply_err(&reply_to, id, "closed: plugin view was closed or replaced");
        }
        outcome = tokio::time::timeout(std_bridge_timeout(), future) => {
            if session_cancel.is_cancelled() {
                call_cancel.cancel();
                drop(permit);
                status = "closed";
                reply_err(&reply_to, id, "closed: plugin view was closed or replaced");
            } else {
                drop(permit);
                match outcome {
                    Ok(Ok(result)) => {
                        match serde_json::to_vec(&result) {
                            Ok(bytes) if bytes.len() <= MAX_BRIDGE_PAYLOAD_BYTES => {
                                status = "ok";
                                let seq = seq.fetch_add(1, Ordering::SeqCst) + 1;
                                reply_ok(&reply_to, id, &json!({ "ok": true, "seq": seq, "snapshot": result }));
                            }
                            Ok(_) => {
                                status = "payload_too_large";
                                reply_err(&reply_to, id, "payload_too_large: business response exceeds 1 MiB limit");
                            }
                            Err(error) => {
                                status = "error";
                                reply_err(&reply_to, id, format!("protocol: invalid business result: {error}"));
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
                        reply_err(&reply_to, id, format_bridge_error(&error));
                    }
                    Err(_) => {
                        call_cancel.cancel();
                        status = "timeout";
                        reply_err(&reply_to, id, "timeout: business call timed out");
                    }
                }
            }
        }
    }

    tracing::info!(
        target: "plugin_bridge",
        plugin_id = %plugin_id,
        view_id = %view_id,
        operation = %operation.name(),
        status,
        duration_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
        "plugin view business call finished"
    );
}

/// Business calls get the worker's invocation ceiling: a catalog refresh has its
/// own network deadline underneath it, and a shorter cap would abort it early.
fn std_bridge_timeout() -> std::time::Duration {
    std::time::Duration::from_secs(90)
}

fn format_bridge_error(error: &Error) -> String {
    match error {
        Error::Timeout(_) => "timeout: plugin call timed out".into(),
        Error::Busy(_) => "busy: plugin is busy".into(),
        Error::Cancelled => "closed: plugin view was cancelled".into(),
        Error::NotFound(message)
        | Error::Config(message)
        | Error::Protocol(message)
        | Error::Provider(message)
        | Error::Runtime(message)
        | Error::Storage(message) => sanitize_bridge_message(message),
        _ => "error: plugin call failed".into(),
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

    #[tokio::test]
    async fn outbound_queue_bounds_bytes_emits_fatal_error_on_overflow_and_closes() {
        let queue = OutboundQueue::new(512);
        assert!(matches!(queue.push("a".repeat(200)), PushOutcome::Enqueued));
        assert!(matches!(queue.push("b".repeat(200)), PushOutcome::Enqueued));
        assert_eq!(queue.queued_bytes(), 400);
        assert!(!queue.is_closed());

        // Pushing past 512 bytes clears stale backlog, closes queue, and emits terminal error.
        assert!(matches!(
            queue.push("c".repeat(200)),
            PushOutcome::Overflowed
        ));
        assert!(queue.is_closed());
        assert_eq!(queue.queued_bytes(), overflow_error_frame().len());
        assert!(matches!(queue.push("d".repeat(10)), PushOutcome::Closed));

        let batch = queue.pop_batch().await;
        assert_eq!(batch.len(), 1);
        let parsed: JsonValue = serde_json::from_str(&batch[0]).expect("valid error JSON");
        assert_eq!(parsed["type"], "error");
        assert_eq!(parsed["fatal"], true);
        assert!(
            parsed["message"]
                .as_str()
                .is_some_and(|m| m.contains("outbound_overflow"))
        );

        assert_eq!(queue.queued_bytes(), 0);
        assert_eq!(queue.pop_batch().await, Vec::<String>::new());
    }

    #[tokio::test]
    async fn outbound_queue_close_wakes_waiting_consumer_with_empty_batch() {
        let queue = Arc::new(OutboundQueue::new(1024));
        let waiter = {
            let q = Arc::clone(&queue);
            tokio::spawn(async move { q.pop_batch().await })
        };
        tokio::task::yield_now().await;
        queue.close();
        let batch = tokio::time::timeout(std::time::Duration::from_secs(1), waiter)
            .await
            .expect("waiter should wake on close")
            .expect("waiter task should succeed");
        assert_eq!(batch, Vec::<String>::new());
    }
}
