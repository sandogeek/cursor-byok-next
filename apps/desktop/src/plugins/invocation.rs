//! Tracks in-flight plugin invocations, concurrency budgets, and stream state.

use std::{
    collections::{HashMap, HashSet},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU8, AtomicU16, AtomicUsize, Ordering},
    },
};

use tokio::sync::{mpsc, watch};
use tokio_util::sync::CancellationToken;

use super::{Error, Result};
use crate::{calls::CallRecorder, model::ModelInvocation, provider::ModelEvent};

/// Events one invocation may have queued for its consumer. Bounded so a plugin
/// that emits faster than the model pipeline drains cannot grow memory without
/// limit; a full queue ends the invocation instead of dropping events silently.
pub(super) const EVENT_QUEUE_ITEMS: usize = 4_096;
/// Live invocations one worker serves at once. Each costs a task plus its event
/// queue, so a burst is capped rather than spawned without bound.
const MAX_ACTIVE_INVOCATIONS: usize = 16;
/// `host_call`s one invocation may have in flight. A plugin that fans out calls
/// without awaiting them is rejected past this instead of spawning forever.
pub(super) const MAX_HOST_CALLS_PER_INVOCATION: usize = 8;

/// One item a plugin invocation produces: a streamed model event, or the
/// terminal result that ends the invocation.
#[derive(Debug)]
pub enum WorkerStreamItem {
    Event(ModelEvent),
    Result(Result<serde_json::Value>),
}

/// Per-invocation concurrency, so a plugin cannot spawn without bound.
pub(super) struct InvocationBudget {
    host_calls: AtomicUsize,
}

impl InvocationBudget {
    fn new() -> Self {
        Self {
            host_calls: AtomicUsize::new(0),
        }
    }

    /// Takes one `host_call` slot, or reports the invocation is saturated.
    pub(super) fn try_acquire_host_call(&self) -> bool {
        let mut current = self.host_calls.load(Ordering::Relaxed);
        loop {
            if current >= MAX_HOST_CALLS_PER_INVOCATION {
                return false;
            }
            match self.host_calls.compare_exchange_weak(
                current,
                current + 1,
                Ordering::AcqRel,
                Ordering::Relaxed,
            ) {
                Ok(_) => return true,
                Err(actual) => current = actual,
            }
        }
    }

    pub(super) fn release_host_call(&self) {
        self.host_calls.fetch_sub(1, Ordering::AcqRel);
    }
}

pub(super) struct Pending(parking_lot::Mutex<PendingInvocationMap>);

/// The invocation registry while the worker runs, or `None` once it stopped.
type PendingInvocationMap = Option<HashMap<String, PendingInvocation>>;

struct PendingInvocation {
    items: mpsc::Sender<WorkerStreamItem>,
    active: watch::Sender<()>,
    state: Arc<InvocationState>,
    budget: Arc<InvocationBudget>,
}

pub(super) struct InvocationGuard {
    id: String,
    pending: Arc<Pending>,
}

impl InvocationGuard {
    pub(super) fn id(&self) -> &str {
        &self.id
    }
}

impl Drop for InvocationGuard {
    fn drop(&mut self) {
        self.pending.remove(&self.id);
    }
}

/// A registered invocation's handles: deregistration guard, output receiver,
/// liveness sender/watch pair for the VM bridge.
pub(super) type RegisteredInvocation = (
    InvocationGuard,
    mpsc::Receiver<WorkerStreamItem>,
    mpsc::Sender<WorkerStreamItem>,
    watch::Receiver<()>,
);

impl Pending {
    pub(super) fn open() -> Self {
        Self(parking_lot::Mutex::new(Some(HashMap::new())))
    }

    /// Registers one in-flight invocation. `self` stays an `Arc` at the call
    /// site because the returned guard must keep the map alive.
    pub(super) fn register(
        self: &Arc<Self>,
        mut state: InvocationState,
    ) -> Result<RegisteredInvocation> {
        let id = uuid::Uuid::new_v4().to_string();
        let mut pending = self.0.lock();
        let map = pending
            .as_mut()
            .ok_or_else(|| Error::Provider("plugin worker stopped".into()))?;
        if map.len() >= MAX_ACTIVE_INVOCATIONS {
            return Err(Error::Provider(format!(
                "plugin worker is already running {MAX_ACTIVE_INVOCATIONS} invocations"
            )));
        }
        let (items, receiver) = state.bind_channel();
        let (active, active_rx) = watch::channel(());
        map.insert(
            id.clone(),
            PendingInvocation {
                items: items.clone(),
                active,
                state: Arc::new(state),
                budget: Arc::new(InvocationBudget::new()),
            },
        );
        Ok((
            InvocationGuard {
                id,
                pending: Arc::clone(self),
            },
            receiver,
            items,
            active_rx,
        ))
    }

    pub(super) fn sender(&self, id: &str) -> Option<mpsc::Sender<WorkerStreamItem>> {
        self.0
            .lock()
            .as_ref()?
            .get(id)
            .map(|invocation| invocation.items.clone())
    }

    pub(super) fn remove_and_fail(&self, id: &str, error: Error) {
        if let Some(PendingInvocation { items, active, .. }) = self.remove(id) {
            drop(active);
            let _ = items.try_send(WorkerStreamItem::Result(Err(error)));
        }
    }

    /// Delivers a terminal `Result` frame, waking the consumer with the failure the
    /// host observed, or the plugin's own explanation when the host saw nothing
    /// it can classify.
    pub(super) fn complete_result(&self, id: &str, result: serde_json::Value, error: Option<&str>) {
        if let Some(PendingInvocation {
            items,
            active,
            state,
            budget: _,
        }) = self.remove(id)
        {
            drop(active);
            let value = if error.is_some() {
                Err(state.failure(error))
            } else {
                Ok(result)
            };
            let _ = items.try_send(WorkerStreamItem::Result(value));
        }
    }

    fn remove(&self, id: &str) -> Option<PendingInvocation> {
        let invocation = self.0.lock().as_mut()?.remove(id)?;
        invocation.state.cancel();
        Some(invocation)
    }

    /// The state and liveness watch one `host_call` runs under, plus the budget
    /// the spawned call must hold a slot in.
    pub(super) fn authorization(
        &self,
        id: &str,
    ) -> Option<(
        Arc<InvocationState>,
        watch::Receiver<()>,
        Arc<InvocationBudget>,
    )> {
        let pending = self.0.lock();
        let invocation = pending.as_ref()?.get(id)?;
        Some((
            Arc::clone(&invocation.state),
            invocation.active.subscribe(),
            Arc::clone(&invocation.budget),
        ))
    }

    pub(super) fn is_closed(&self) -> bool {
        self.0.lock().is_none()
    }

    pub(super) fn active_count(&self) -> usize {
        self.0.lock().as_ref().map_or(0, HashMap::len)
    }

    pub(super) fn close(&self, message: &str) {
        let pending = self.0.lock().take();
        for (
            _,
            PendingInvocation {
                items,
                active,
                state,
                ..
            },
        ) in pending.into_iter().flatten()
        {
            state.cancel();
            drop(active);
            // A full queue cannot take the terminal error; the consumer ends when
            // the sender drops with this map, so nothing is silently "completed".
            let _ = items.try_send(WorkerStreamItem::Result(Err(Error::Provider(
                message.into(),
            ))));
        }
    }
}

/// Host-observed transport/policy failure categories recorded without leaking
/// untrusted URLs, headers, or upstream bodies into `catalogError`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum HostFailureKind {
    None,
    NetworkTimeout,
    NetworkConnect,
    NetworkRequest,
    ResponseTooLarge,
    AccessDenied,
}

impl HostFailureKind {
    const fn into_u8(self) -> u8 {
        match self {
            Self::None => 0,
            Self::NetworkTimeout => 1,
            Self::NetworkConnect => 2,
            Self::NetworkRequest => 3,
            Self::ResponseTooLarge => 4,
            Self::AccessDenied => 5,
        }
    }

    const fn from_u8(value: u8) -> Self {
        match value {
            1 => Self::NetworkTimeout,
            2 => Self::NetworkConnect,
            3 => Self::NetworkRequest,
            4 => Self::ResponseTooLarge,
            5 => Self::AccessDenied,
            _ => Self::None,
        }
    }
}

/// The longest plugin sentence the host repeats, and the longest word in one:
/// a key or a URL arrives as a single long token, prose does not.
const MAX_REPORTED_DETAIL: usize = 160;
const MAX_PLAIN_TOKEN: usize = 48;

/// The status of the last HTTP response one invocation received.
///
/// The host records it without deciding which request mattered; the plugin owns
/// that judgement and the host only repeats what it saw.
#[derive(Debug, Default)]
struct ObservedStatus(AtomicU16);

impl ObservedStatus {
    fn record(&self, status: u16) {
        self.0.store(status, Ordering::Relaxed);
    }

    fn last(&self) -> Option<u16> {
        match self.0.load(Ordering::Relaxed) {
            0 => None,
            status => Some(status),
        }
    }
}

pub(super) struct InvocationState {
    allowed_origins: HashSet<String>,
    static_host_override: Option<HashSet<String>>,
    observed_status: ObservedStatus,
    host_failure: AtomicU8,
    cancellation: CancellationToken,
    recorder: Option<CallRecorder>,
    recorder_claimed: AtomicBool,
    model: Option<Arc<ModelInvocation>>,
    events: parking_lot::Mutex<Option<mpsc::Sender<WorkerStreamItem>>>,
}

impl InvocationState {
    pub(super) fn new(
        allowed_origins: HashSet<String>,
        cancellation: CancellationToken,
        recorder: Option<CallRecorder>,
        model: Option<Arc<ModelInvocation>>,
    ) -> Self {
        Self {
            allowed_origins,
            static_host_override: None,
            observed_status: ObservedStatus::default(),
            host_failure: AtomicU8::new(HostFailureKind::None.into_u8()),
            cancellation,
            recorder,
            recorder_claimed: AtomicBool::new(false),
            model,
            events: parking_lot::Mutex::new(None),
        }
    }

    pub(super) fn record_host_failure(&self, kind: HostFailureKind) {
        self.host_failure.store(kind.into_u8(), Ordering::Relaxed);
    }

    fn host_failure(&self) -> HostFailureKind {
        HostFailureKind::from_u8(self.host_failure.load(Ordering::Relaxed))
    }

    pub(super) fn with_static_host_override(mut self, hosts: HashSet<String>) -> Self {
        self.static_host_override = Some(hosts);
        self
    }

    pub(super) fn is_static_host_allowed(
        &self,
        plugin_hosts: &HashSet<String>,
        host: &str,
    ) -> bool {
        match &self.static_host_override {
            Some(allowed) => allowed.contains(host),
            None => plugin_hosts.contains(host),
        }
    }

    fn bind_channel(
        &mut self,
    ) -> (
        mpsc::Sender<WorkerStreamItem>,
        mpsc::Receiver<WorkerStreamItem>,
    ) {
        let (items, receiver) = mpsc::channel(EVENT_QUEUE_ITEMS);
        *self.events.lock() = Some(items.clone());
        (items, receiver)
    }

    pub(super) fn is_allowed_origin(&self, origin: &str) -> bool {
        self.allowed_origins.contains(origin)
    }

    /// Records the status of the last HTTP response this invocation received.
    ///
    /// The host reports only what it saw; it does not decide which request was
    /// the provider's catalog lookup. The plugin makes that judgement, and the
    /// response it gave up on is the last one it got, so that status is the one
    /// the host repeats.
    pub(super) fn record_response_status(&self, status: u16) {
        self.observed_status.record(status);
    }

    pub(super) async fn cancelled(&self) {
        self.cancellation.cancelled().await;
    }

    pub(super) fn is_cancelled(&self) -> bool {
        self.cancellation.is_cancelled()
    }

    pub(super) fn child_cancellation(&self) -> CancellationToken {
        self.cancellation.child_token()
    }

    pub(super) fn cancel(&self) {
        self.cancellation.cancel();
    }

    #[cfg(test)]
    pub(super) fn set_model(&mut self, model: Arc<ModelInvocation>) {
        self.model = Some(model);
    }

    pub(super) fn claim_recorder(&self) -> Option<CallRecorder> {
        self.recorder.as_ref().and_then(|recorder| {
            self.recorder_claimed
                .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                .ok()
                .map(|_| recorder.clone())
        })
    }

    pub(super) fn emit(&self, event: ModelEvent) {
        let Some(events) = self.events.lock().as_ref().cloned() else {
            return;
        };
        if events.try_send(WorkerStreamItem::Event(event)).is_err() {
            self.cancellation.cancel();
            // The consumer fell behind its budget. End the invocation with an
            // explicit error instead of dropping an event and continuing as
            // if the stream were still complete.
            let _ = events.try_send(WorkerStreamItem::Result(Err(Error::Provider(
                "plugin event queue overflowed; the invocation was ended".into(),
            ))));
        }
    }

    pub(super) fn model(&self) -> Result<&ModelInvocation> {
        self.model.as_deref().ok_or_else(|| {
            Error::Protocol("protocol.stream requires a registered model request".into())
        })
    }

    /// Composes the failure a caller sees when the plugin reported `detail`.
    ///
    /// The plugin owns the judgement — which request was its catalog lookup and
    /// whether the answer was usable — so the host cannot ask it again here. The
    /// host owns what is *said*: the transport or policy failure it witnessed,
    /// or the HTTP status it saw. Only when the host observed neither does the
    /// plugin's own sentence survive, and then only through [`safe_detail`]: one
    /// short plain line, no URL, path, markup, or key-shaped token.
    pub(super) fn failure(&self, detail: Option<&str>) -> Error {
        match self.host_failure() {
            HostFailureKind::NetworkTimeout => {
                return Error::Provider(super::text("plugin.error.network_timeout"));
            }
            HostFailureKind::NetworkConnect => {
                return Error::Provider(super::text("plugin.error.network_connect"));
            }
            HostFailureKind::NetworkRequest => {
                return Error::Provider(super::text("plugin.error.network_request"));
            }
            HostFailureKind::ResponseTooLarge => {
                return Error::Provider(super::text("plugin.error.response_too_large"));
            }
            HostFailureKind::AccessDenied => {
                return Error::Provider(super::text("plugin.error.access_denied"));
            }
            HostFailureKind::None => {}
        }
        match self.observed_status.last() {
            // Statuses that mean "this answer is not usable" come first; a
            // redirect or a 1xx is a transport oddity, not a bad catalog.
            Some(status @ (300..=599)) => Error::Provider(super::text_args(
                "plugin.error.http_status",
                &[("status", &status)],
            )),
            Some(200..=299) => Error::Provider(
                detail
                    .and_then(safe_detail)
                    .unwrap_or_else(|| super::text("plugin.error.invalid_response")),
            ),
            Some(_) | None => Error::Provider(
                detail
                    .and_then(safe_detail)
                    .unwrap_or_else(|| super::text("plugin.error.failed")),
            ),
        }
    }
}

/// The plugin's own explanation, kept only when it reads as prose the app may
/// repeat: one short line, no URL, path, markup, control character, or long
/// unbroken token (a key or a URL is one token; prose is not).
fn safe_detail(detail: &str) -> Option<String> {
    let line = detail.lines().next()?.trim();
    if line.is_empty() || line.len() > MAX_REPORTED_DETAIL {
        return None;
    }
    let plain = line.chars().all(|character| {
        !character.is_control()
            && !matches!(
                character,
                '/' | '\\' | '@' | '{' | '}' | '<' | '>' | '|' | '`' | '"'
            )
    });
    let no_secret_token = line
        .split_whitespace()
        .all(|token| token.len() <= MAX_PLAIN_TOKEN);
    (plain && no_secret_token).then(|| line.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn empty_invocation() -> InvocationState {
        InvocationState::new(HashSet::new(), CancellationToken::new(), None, None)
    }

    /// What a caller sees for an invocation that fails with no HTTP response and
    /// no transport failure of its own: the plugin's explanation, or the host's.
    fn unexplained_or(detail: &str) -> String {
        let invocation = empty_invocation();
        invocation.failure(Some(detail)).to_string()
    }

    #[test]
    fn a_plugin_explanation_is_kept_only_when_it_reads_as_plain_sentences() {
        assert_eq!(
            unexplained_or("no gateway configured"),
            "no gateway configured"
        );
        // A path, a URL, markup, or a long token is how a body or a key leaks.
        for unsafe_detail in [
            "failed near /v1/models",
            "see https://gateway.example.com/x",
            "{\"error\":\"quota\"}",
            "<html>bad gateway</html>",
            "key sk-abcdefghijklmnopqrstuvwxyz0123456789abcdefghijklmnop",
        ] {
            assert_eq!(
                unexplained_or(unsafe_detail),
                "plugin.error.failed",
                "detail: {unsafe_detail}"
            );
        }
        // Only the first line survives; the rest of a stack trace does not.
        assert_eq!(
            unexplained_or("gateway offline\n  at catalog line 42"),
            "gateway offline"
        );
        assert_eq!(
            unexplained_or(&"word ".repeat(40)),
            "plugin.error.failed",
            "an over-long message is not repeated"
        );
    }

    #[tokio::test]
    async fn pending_authorization_ends_on_completion_and_drop() {
        let pending = Arc::new(Pending::open());
        let (completed, mut receiver, items, _) = pending.register(empty_invocation()).unwrap();
        let (_, mut active, _) = pending.authorization(completed.id()).unwrap();
        let removed = pending.remove(completed.id()).unwrap();
        drop(removed.active);
        drop(items);
        removed
            .items
            .try_send(WorkerStreamItem::Result(Ok(serde_json::Value::Null)))
            .unwrap();
        match receiver.recv().await {
            Some(WorkerStreamItem::Result(Ok(value))) => assert!(value.is_null()),
            other => panic!("expected result, got {other:?}"),
        }
        assert!(active.changed().await.is_err());
        assert!(pending.authorization(completed.id()).is_none());

        let (cancelled, mut receiver, _, _) = pending.register(empty_invocation()).unwrap();
        let id = cancelled.id().to_owned();
        let (_, mut active, _) = pending.authorization(&id).unwrap();
        drop(cancelled);
        assert!(receiver.recv().await.is_none());
        assert!(active.changed().await.is_err());
        assert!(pending.authorization(&id).is_none());
    }

    #[tokio::test]
    async fn invocation_timeout_drops_its_pending_entry() {
        let pending = Arc::new(Pending::open());
        let mut id = None;
        let timed_out = tokio::time::timeout(Duration::from_millis(1), async {
            let (request, mut result, _, _) = pending.register(empty_invocation()).unwrap();
            id = Some(request.id().to_owned());
            result.recv().await
        })
        .await;
        assert!(timed_out.is_err());
        assert!(pending.authorization(&id.unwrap()).is_none());
    }

    #[tokio::test]
    async fn closing_one_generation_revokes_only_its_invocations() {
        let old = Arc::new(Pending::open());
        let (old_request, mut failed, _, _) = old.register(empty_invocation()).unwrap();
        let (_, mut active, _) = old.authorization(old_request.id()).unwrap();
        let new = Arc::new(Pending::open());
        let (new_request, mut unaffected, _, _) = new.register(empty_invocation()).unwrap();
        old.close("plugin worker exited");
        match failed.recv().await {
            Some(WorkerStreamItem::Result(Err(error))) => {
                assert!(error.to_string().contains("worker exited"));
            }
            other => panic!("expected failed result, got {other:?}"),
        }
        assert!(active.changed().await.is_err());
        assert!(old.authorization(old_request.id()).is_none());
        assert!(old.register(empty_invocation()).is_err());
        assert!(new.authorization(new_request.id()).is_some());
        assert!(unaffected.try_recv().is_err());
    }

    #[test]
    fn invoke_handles_are_taken_before_the_request_is_sent() {
        let pending = Arc::new(Pending::open());
        let (guard, mut receiver, items, active) = pending.register(empty_invocation()).unwrap();
        pending.remove(guard.id());
        let _ = items.try_send(WorkerStreamItem::Result(Ok(
            serde_json::json!({"ok": true}),
        )));
        drop(active);
        let Some(WorkerStreamItem::Result(Ok(value))) = receiver.try_recv().ok() else {
            panic!("pre-send handles must still receive the worker result");
        };
        assert_eq!(value["ok"], true);
        drop(guard);
    }

    #[tokio::test]
    async fn register_rejects_more_than_the_active_invocation_budget() {
        let pending = Arc::new(Pending::open());
        let mut guards = Vec::new();
        for _ in 0..MAX_ACTIVE_INVOCATIONS {
            guards.push(pending.register(empty_invocation()).unwrap());
        }
        let overflow = pending.register(empty_invocation());
        assert!(overflow.is_err(), "a burst must be capped");
        drop(guards);
    }

    #[test]
    fn host_observed_failures_surface_safe_categories_without_leaking_secrets() {
        let regular = empty_invocation();
        assert_eq!(regular.failure(None).to_string(), "plugin.error.failed");

        regular.record_host_failure(HostFailureKind::NetworkTimeout);
        assert_eq!(
            regular.failure(None).to_string(),
            "plugin.error.network_timeout"
        );
        regular.record_host_failure(HostFailureKind::NetworkConnect);
        assert_eq!(
            regular.failure(None).to_string(),
            "plugin.error.network_connect"
        );
    }

    #[test]
    fn the_host_reports_the_status_it_saw_and_not_the_path_that_produced_it() {
        // Whatever path a provider lists its catalog from, a 503 is reported the
        // same way: the host sees a status, and the plugin decided it was fatal.
        for _path in ["/v1/models", "/models", "/openai/deployments/models"] {
            let invocation = empty_invocation();
            invocation.record_response_status(503);
            assert_eq!(
                invocation.failure(None).to_string(),
                "plugin.error.http_status (status=503)"
            );
        }
    }

    #[test]
    fn a_status_the_host_saw_outranks_the_plugins_own_wording() {
        let invocation = empty_invocation();
        invocation.record_response_status(503);
        // A plugin that repeats the status would add nothing; one that quotes the
        // body must not get it onto the screen through this path.
        assert_eq!(
            invocation
                .failure(Some("upstream said FAKE_KEY is invalid"))
                .to_string(),
            "plugin.error.http_status (status=503)"
        );
    }

    #[test]
    fn a_successful_status_means_the_plugin_rejected_the_content_itself() {
        let invocation = empty_invocation();
        invocation.record_response_status(200);
        assert_eq!(
            invocation.failure(None).to_string(),
            "plugin.error.invalid_response"
        );
        assert_eq!(
            invocation
                .failure(Some("the model list was empty"))
                .to_string(),
            "the model list was empty",
            "the plugin judges content it read itself"
        );
        // Only statuses that mean "this answer is unusable" name themselves.
        for status in [199_u16, 302, 404, 500] {
            let invocation = empty_invocation();
            invocation.record_response_status(status);
            assert_eq!(
                invocation.failure(None).to_string(),
                if (300..=599).contains(&status) {
                    format!("plugin.error.http_status (status={status})")
                } else {
                    "plugin.error.failed".into()
                },
                "status {status}"
            );
        }
    }

    #[test]
    fn transport_failures_outrank_a_status_the_host_also_saw() {
        let invocation = empty_invocation();
        invocation.record_response_status(500);
        invocation.record_host_failure(HostFailureKind::NetworkTimeout);
        assert_eq!(
            invocation.failure(None).to_string(),
            "plugin.error.network_timeout"
        );
    }
}
