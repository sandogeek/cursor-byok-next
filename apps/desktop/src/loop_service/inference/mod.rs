//! Owns one client-loop inference stream per Cursor request ID.

use std::{
    collections::{BTreeMap, HashMap},
    sync::{Arc, Weak},
};

use bytes::Bytes;
use futures_util::{StreamExt, future::Shared};
use parking_lot::Mutex;
use prost::Message;
use tokio::{
    sync::{Mutex as AsyncMutex, Notify, mpsc, watch},
    task::JoinSet,
};
use tokio_util::sync::CancellationToken;

use crate::{
    Error, Result,
    calls::{CallRecorder, CallStore, NewLlmCall, provider_request_url},
    harness::GrokSideCallModels,
    loop_service::{
        handshake::{AskQuestionSettings, SubagentMode, agent_mode_configs},
        knowledge::KnowledgeService,
        model_vendor::{self, LocalModel},
        output::OutputHub,
        overflow, project,
        response_info::{ResponseEncoder, stream_response},
        run_ready,
        subagent_models::{self, ByokModel},
    },
    model::{CUSTOM_MODEL_ID_PREFIX, CatalogModel, ModelInvocation, ModelLatency},
    protocol::{
        self,
        proto::{agent::v1 as agent, inference::v1 as pb},
    },
    providers::ProviderStore,
    saturating,
};

const DISCONNECTED_RUN_GRACE: std::time::Duration = std::time::Duration::from_secs(300);
/// How long `RunInferenceSSE` waits for `BidiAppend` to record a route, and
/// how long a local Run may exist with no SSE subscriber. Matches Cursor's
/// `StallDetector` default `failTimeoutMs` (30 s): past that the client has
/// already given up, so hanging here only leaks the serve task and any
/// in-flight plugin HTTP.
const RUN_HANDSHAKE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);
/// Cursor's local-loop `StallDetector` resets only on inbound server frames
/// (default `failTimeoutMs` is 30 s). Emitting heartbeats at 10 s matches
/// Cursor's `SERVER_HEARTBEAT_INTERVAL_MS` so slow TTFT or long local tools do
/// not cut the run.
const SERVER_HEARTBEAT_INTERVAL: std::time::Duration = std::time::Duration::from_secs(10);
/// Client frames a run may buffer before `BidiAppend` starts waiting on the
/// consumer, so a slow turn applies backpressure instead of growing without end.
const RUN_INPUT_QUEUE_FRAMES: usize = 64;
/// Cursor's `BidiBaseTransport` allows up to `BIDI_APPEND_WINDOW` (32)
/// unacknowledged `BidiAppend` RPCs in flight at once, so frames after
/// `RunReady` (such as a small `ClientHeartbeat` or `FinishRun` overtaking a
/// large `InvokeModel`, or a retried request) can arrive out of order. Keep
/// double that window while still rejecting unbounded sequence jumps.
const MAX_APPEND_REORDER_WINDOW: i64 = 64;
/// The `RunInferenceInvocationError` codes Cursor reads: 13 is an internal
/// failure, 3 is a rejected argument, matching gRPC's own numbering.
const INVOCATION_CODE_INTERNAL: i32 = 13;
const INVOCATION_CODE_INVALID_ARGUMENT: i32 = 3;

#[derive(Clone)]
pub(crate) struct InferenceService {
    state: Arc<Mutex<HashMap<String, InferenceRoute>>>,
    pending: Arc<Mutex<HashMap<String, RouteDecision>>>,
    changed: Arc<Notify>,
    providers: ProviderStore,
    knowledge: KnowledgeService,
    calls: CallStore,
    auto_review_model: watch::Receiver<Option<String>>,
    ask_question: watch::Receiver<AskQuestionSettings>,
    subagent_mode: watch::Receiver<SubagentMode>,
    grok_side_call_models: watch::Receiver<GrokSideCallModels>,
}

type RouteDecision = Shared<tokio::sync::oneshot::Receiver<Result<InferenceRoute, Arc<Error>>>>;

/// Only the first start owns this entry. Dropping its future removes the entry
/// and closes the channel, so existing followers fail rather than leaking upstream.
struct Resolving<'a> {
    service: &'a InferenceService,
    id: &'a str,
}

impl Drop for Resolving<'_> {
    fn drop(&mut self) {
        self.service.pending.lock().remove(self.id);
    }
}

async fn decision(waiting: RouteDecision) -> Result<InferenceRoute> {
    waiting
        .await
        .map_err(|_| Error::Cancelled)?
        .map_err(|error| route_error(&error))
}

// Preserve the HTTP classification of start validation and plugin lookup for
// concurrent requests; the general application error is not Clone.
fn route_error(error: &Error) -> Error {
    match error {
        Error::NotFound(message) => Error::NotFound(message.clone()),
        Error::Protocol(message) => Error::Protocol(message.clone()),
        other => Error::Runtime(other.to_string()),
    }
}

impl std::fmt::Debug for InferenceService {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("InferenceService")
            .finish_non_exhaustive()
    }
}

/// Where one Cursor request is served: a run this app owns, or Cursor itself.
#[derive(Clone)]
pub(crate) enum InferenceRoute {
    Local(Arc<Run>),
    Upstream,
}

impl std::fmt::Debug for InferenceRoute {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Local(_) => formatter.write_str("Local(..)"),
            Self::Upstream => formatter.write_str("Upstream"),
        }
    }
}

/// One client-loop inference run: its input channel, output hub, sequence inbox, subscriptions and cancellation.
pub(crate) struct Run {
    input: mpsc::Sender<pb::RunInferenceClientMessage>,
    output: Arc<OutputHub>,
    inbox: AsyncMutex<AppendInbox>,
    subscriptions: Mutex<Subscriptions>,
    cancellation: CancellationToken,
}

#[derive(Default)]
struct AppendInbox {
    next: i64,
    pending: BTreeMap<i64, pb::RunInferenceClientMessage>,
    // Only populated after input closes; bounded by the reorder window.
    acked_at_close: Vec<i64>,
}

impl AppendInbox {
    fn discard_payloads(&mut self) {
        self.acked_at_close
            .extend(std::mem::take(&mut self.pending).into_keys());
    }
}

#[derive(Default)]
struct Subscriptions {
    active: usize,
    generation: u64,
}

/// Keeps a run alive while a client stream is attached; dropping the last one starts the disconnect grace timer.
pub(crate) struct Subscription {
    service: InferenceService,
    request_id: String,
    run: Arc<Run>,
}

impl Drop for Subscription {
    fn drop(&mut self) {
        let Some(generation) = self.run.detach_subscriber() else {
            return;
        };
        let state = Arc::downgrade(&self.service.state);
        let run = Arc::downgrade(&self.run);
        // `Drop` hands the guard the id by move so no copy of the key is made.
        let request_id = std::mem::take(&mut self.request_id);
        tokio::spawn(async move {
            tokio::time::sleep(DISCONNECTED_RUN_GRACE).await;
            let (Some(state), Some(run)) = (state.upgrade(), run.upgrade()) else {
                return;
            };
            expire_local(&state, &request_id, &run, generation);
        });
    }
}

struct ServeContext {
    output: Arc<OutputHub>,
    providers: ProviderStore,
    calls: CallStore,
    run_id: String,
    conversation_id: String,
    model_id: String,
    model: Option<LocalModel>,
    auto_review_active: bool,
    ask_question: AskQuestionSettings,
    subagent_mode: SubagentMode,
    grok_side_call_models: GrokSideCallModels,
    knowledge: KnowledgeService,
    state: Arc<Mutex<HashMap<String, InferenceRoute>>>,
    run: Weak<Run>,
}

impl InferenceService {
    /// The service over custom providers, the rule store and the call log,
    /// with local Auto-Review classification disabled and default `AskQuestion` settings.
    #[cfg(test)]
    pub fn new(providers: ProviderStore, knowledge: KnowledgeService, calls: CallStore) -> Self {
        let (_, auto_review_model) = watch::channel(None);
        let (_, ask_question) = watch::channel(AskQuestionSettings::default());
        let (_, subagent_mode) = watch::channel(SubagentMode::default());
        let (_, grok_side_call_models) = watch::channel(GrokSideCallModels::default());
        Self::with_settings(
            providers,
            knowledge,
            calls,
            auto_review_model,
            ask_question,
            subagent_mode,
            grok_side_call_models,
        )
    }

    /// The service over custom providers, the rule store, the call log, and
    /// live subscriptions to the Auto-Review model, `AskQuestion`, subagent mode,
    /// and Grok CLI side-call model overrides.
    pub fn with_settings(
        providers: ProviderStore,
        knowledge: KnowledgeService,
        calls: CallStore,
        auto_review_model: watch::Receiver<Option<String>>,
        ask_question: watch::Receiver<AskQuestionSettings>,
        subagent_mode: watch::Receiver<SubagentMode>,
        grok_side_call_models: watch::Receiver<GrokSideCallModels>,
    ) -> Self {
        Self {
            state: Arc::new(Mutex::new(HashMap::new())),
            pending: Arc::default(),
            changed: Arc::new(Notify::new()),
            providers,
            knowledge,
            calls,
            auto_review_model,
            ask_question,
            subagent_mode,
            grok_side_call_models,
        }
    }

    /// The route recorded for `request_id`, if any.
    pub fn route(&self, request_id: &str) -> Option<InferenceRoute> {
        self.state.lock().get(request_id).cloned()
    }

    /// Waits until `request_id` has a route, which is how the SSE handler learns that `BidiAppend` started a run.
    ///
    /// # Errors
    ///
    /// Times out if no `BidiAppend` records a route within [`RUN_HANDSHAKE_TIMEOUT`].
    pub async fn wait_route(&self, request_id: &str) -> Result<InferenceRoute> {
        tokio::time::timeout(RUN_HANDSHAKE_TIMEOUT, async {
            loop {
                let changed = self.changed.notified();
                tokio::pin!(changed);
                changed.as_mut().enable();
                if let Some(route) = self.followup_route(request_id).await? {
                    return Ok(route);
                }
                changed.await;
            }
        })
        .await
        .map_err(|_| {
            Error::Timeout(format!(
                "RunInferenceSSE waited for BidiAppend route {request_id} for {}s",
                RUN_HANDSHAKE_TIMEOUT.as_secs()
            ))
        })?
    }

    /// A shared Bidi frame with no start only belongs to us if its id has
    /// already been claimed. Never wait for unrelated protocols' ids.
    pub async fn followup_route(&self, request_id: &str) -> Result<Option<InferenceRoute>> {
        let waiting = {
            let pending = self.pending.lock();
            match pending.get(request_id) {
                Some(waiting) => waiting.clone(),
                None => return Ok(self.route(request_id)),
            }
        };
        decision(waiting).await.map(Some)
    }

    async fn begin_with(
        &self,
        request_id: &str,
        resolve: impl std::future::Future<Output = Result<InferenceRoute>>,
    ) -> Result<InferenceRoute> {
        use futures_util::FutureExt;
        let claim = {
            let mut pending = self.pending.lock();
            if let Some(route) = self.route(request_id) {
                return Ok(route);
            }
            match pending.entry(request_id.into()) {
                std::collections::hash_map::Entry::Occupied(entry) => Err(entry.get().clone()),
                std::collections::hash_map::Entry::Vacant(entry) => {
                    let (publish, waiting) = tokio::sync::oneshot::channel();
                    entry.insert(waiting.shared());
                    Ok(publish)
                }
            }
        };
        let publish = match claim {
            Ok(publish) => publish,
            Err(waiting) => return decision(waiting).await,
        };
        let _claim = Resolving {
            service: self,
            id: request_id,
        };
        self.changed.notify_waiters();
        let result = resolve.await;
        if let Ok(route) = &result {
            self.state.lock().insert(request_id.into(), route.clone());
            self.changed.notify_waiters();
        }
        let _ = publish.send(
            result
                .as_ref()
                .cloned()
                .map_err(|error| Arc::new(route_error(error))),
        );
        result
    }

    /// Records the route for a run's first message, starting a local run when
    /// the model is a configured custom provider model.
    ///
    /// # Errors
    ///
    /// Fails when `message` does not start a run or when the model id or
    /// conversation id is missing.
    pub async fn begin(
        &self,
        request_id: &str,
        message: &pb::RunInferenceClientMessage,
    ) -> Result<InferenceRoute> {
        self.begin_with(request_id, async {
            self.resolve_start(request_id, message)
        })
        .await
    }

    fn resolve_start(
        &self,
        request_id: &str,
        message: &pb::RunInferenceClientMessage,
    ) -> Result<InferenceRoute> {
        let Some(pb::run_inference_client_message::Message::RunRequest(request)) =
            message.message.as_ref()
        else {
            return Err(Error::Protocol(
                "first RunInference message must start a run".into(),
            ));
        };
        let model_id = request
            .requested_model
            .as_ref()
            .map(|model| model.model_id.as_str())
            .filter(|model| !model.is_empty())
            .ok_or_else(|| Error::Protocol("RunInference model is required".into()))?;
        if request.conversation_id.is_empty() {
            return Err(Error::Protocol(
                "RunInference conversation ID is required".into(),
            ));
        }
        let configured = self.providers.model(model_id);
        let (model_id, configured) = match configured {
            Some(config) => (model_id.to_string(), Some(config)),
            None => match self.resolve_by_display_name(model_id) {
                Some(config) => {
                    tracing::info!(
                        request_id,
                        requested = model_id,
                        resolved = %config.id,
                        "resolved BYOK subagent model by display name"
                    );
                    (config.id.clone(), Some(config))
                }
                None => (model_id.to_string(), None),
            },
        };
        let model_id = model_id.as_str();
        let local = configured.is_some() || model_id.starts_with(CUSTOM_MODEL_ID_PREFIX);
        let route = if local {
            let configured_auto_review = self.auto_review_model.borrow().clone();
            let auto_review_active = match configured_auto_review.as_deref() {
                Some(id) if self.providers.auto_review_model(id).is_some() => true,
                Some(id) => {
                    tracing::warn!(
                        request_id,
                        auto_review_model = id,
                        "configured Auto-Review model is unavailable; classifier disabled for this run"
                    );
                    false
                }
                None => false,
            };
            tracing::info!(
                request_id,
                model_id,
                auto_review_active,
                "routing Cursor RunInference to BYOK provider"
            );
            let (sender, receiver) = mpsc::channel(RUN_INPUT_QUEUE_FRAMES);
            let run = Run::new(sender);
            tokio::spawn(serve(
                ServeContext {
                    output: run.output_hub(),
                    providers: self.providers.clone(),
                    calls: self.calls.clone(),
                    run_id: request_id.into(),
                    conversation_id: request.conversation_id.clone(),
                    model_id: model_id.into(),
                    model: configured.map(|model| LocalModel {
                        display_name: model.display_name,
                        model_id: model.model_id,
                        provider_type: model.provider_type,
                    }),
                    auto_review_active,
                    ask_question: self.ask_question.borrow().clone().normalize(),
                    subagent_mode: *self.subagent_mode.borrow(),
                    grok_side_call_models: self.grok_side_call_models.borrow().clone(),
                    knowledge: self.knowledge.clone(),
                    state: Arc::clone(&self.state),
                    run: Arc::downgrade(&run),
                },
                receiver,
                run.cancellation(),
            ));
            InferenceRoute::Local(Arc::clone(&run))
        } else {
            tracing::info!(
                request_id,
                model_id,
                "routing Cursor RunInference to Cursor upstream"
            );
            InferenceRoute::Upstream
        };
        Ok(route)
    }

    /// Attaches a client stream to `run`, replaying output already emitted. The
    /// subscription takes ownership of the caller's handle, so no clone happens
    /// on a path that runs once per Cursor turn.
    pub fn subscribe(
        &self,
        request_id: String,
        run: Arc<Run>,
    ) -> (mpsc::Receiver<Bytes>, Subscription) {
        (
            run.attach_subscriber(),
            Subscription {
                service: self.clone(),
                request_id,
                run,
            },
        )
    }

    /// Forgets a request id once its client said `FinishRun`.
    pub fn finish(&self, request_id: &str) {
        self.state.lock().remove(request_id);
    }

    fn resolve_by_display_name(&self, requested: &str) -> Option<CatalogModel> {
        let models = self.providers.configured_models();
        let hash = {
            let byok = byok_models(&models);
            subagent_models::resolve(&byok, requested).ok()?.to_owned()
        };
        models.into_iter().find(|model| model.id == hash)
    }
}

/// The borrowed view [`subagent_models::resolve`] needs, so resolving a Task
/// model clones no descriptors.
fn byok_models(models: &[CatalogModel]) -> Vec<ByokModel<'_>> {
    models
        .iter()
        .map(|model| ByokModel {
            hash: &model.id,
            model_id: &model.model_id,
            display_name: &model.display_name,
        })
        .collect()
}

impl Run {
    fn new(input: mpsc::Sender<pb::RunInferenceClientMessage>) -> Arc<Self> {
        Arc::new(Self {
            input,
            output: Arc::new(OutputHub::new()),
            inbox: AsyncMutex::default(),
            subscriptions: Mutex::default(),
            cancellation: CancellationToken::new(),
        })
    }

    /// Appends one client message, buffering out-of-order frames within
    /// [`MAX_APPEND_REORDER_WINDOW`] until the missing sequence numbers arrive.
    ///
    /// The inbox lock stays held across `reserve` so ready frames enter the
    /// channel in sequence order and backpressure propagates to callers, while
    /// reserving capacity before removing buffered items prevents a cancelled
    /// HTTP request from dropping an already-acknowledged frame. Dropping this
    /// future (a cancelled `BidiAppend`) then continues that drain on the `Run`
    /// so already-acked frames still enter the channel once capacity exists.
    pub async fn append(
        self: &Arc<Self>,
        seqno: i64,
        message: pb::RunInferenceClientMessage,
    ) -> Result<()> {
        let _drain = DrainOnDrop(Arc::downgrade(self));
        let mut inbox = self.inbox.lock().await;
        if seqno < 0 {
            return Err(Error::Protocol(format!(
                "RunInference append sequence {seqno} is negative"
            )));
        }
        // Resume any contiguous buffered frames whose prior drain was cancelled
        // while waiting for channel capacity.
        drain_ready(&self.input, &mut inbox).await;
        if seqno < inbox.next
            || inbox.pending.contains_key(&seqno)
            || inbox.acked_at_close.contains(&seqno)
        {
            return Ok(());
        }
        if seqno != inbox.next {
            let ahead = seqno.saturating_sub(inbox.next);
            if ahead >= MAX_APPEND_REORDER_WINDOW {
                return Err(Error::Protocol(format!(
                    "RunInference append sequence {seqno} differs from expected {} (exceeds reorder window {MAX_APPEND_REORDER_WINDOW})",
                    inbox.next
                )));
            }
            if self.input.is_closed() {
                inbox.discard_payloads();
                return Err(Error::Protocol("RunInference stream has ended".into()));
            }
            inbox.pending.insert(seqno, message);
            return Ok(());
        }
        if let Ok(permit) = self.input.reserve().await {
            permit.send(message);
            inbox.next = inbox.next.saturating_add(1);
        } else {
            inbox.discard_payloads();
            return Err(Error::Protocol("RunInference stream has ended".into()));
        }
        drain_ready(&self.input, &mut inbox).await;
        Ok(())
    }

    async fn close_input(owner: &Weak<Self>, input: mpsc::Receiver<pb::RunInferenceClientMessage>) {
        // A drainer can hold the inbox lock waiting for capacity. Wake it first.
        drop(input);
        if let Some(run) = owner.upgrade() {
            run.inbox.lock().await.discard_payloads();
        }
    }

    fn output_hub(&self) -> Arc<OutputHub> {
        Arc::clone(&self.output)
    }

    fn cancellation(&self) -> CancellationToken {
        self.cancellation.clone()
    }

    fn attach_subscriber(&self) -> mpsc::Receiver<Bytes> {
        let mut subscriptions = self.subscriptions.lock();
        subscriptions.active += 1;
        subscriptions.generation += 1;
        drop(subscriptions);
        self.output.subscribe()
    }

    fn detach_subscriber(&self) -> Option<u64> {
        let mut subscriptions = self.subscriptions.lock();
        subscriptions.active -= 1;
        (subscriptions.active == 0).then_some(subscriptions.generation)
    }

    fn idle_at(&self, generation: u64) -> bool {
        let subscriptions = self.subscriptions.lock();
        subscriptions.active == 0 && subscriptions.generation == generation
    }

    fn shut_down(&self) {
        self.cancellation.cancel();
        self.output.close();
    }

    fn never_subscribed(&self) -> bool {
        self.idle_at(0)
    }

    fn continue_drain_if_pending(self: &Arc<Self>) {
        if let Ok(inbox) = self.inbox.try_lock()
            && !inbox.pending.contains_key(&inbox.next)
        {
            return;
        }
        let run = Arc::clone(self);
        tokio::spawn(async move {
            let mut inbox = run.inbox.lock().await;
            drain_ready(&run.input, &mut inbox).await;
        });
    }
}

/// Continues draining already-acked frames if this `append` is cancelled while
/// waiting for channel capacity. Locals drop in reverse order, so the inbox
/// lock is released before this runs.
struct DrainOnDrop(Weak<Run>);

impl Drop for DrainOnDrop {
    fn drop(&mut self) {
        let Some(run) = self.0.upgrade() else {
            return;
        };
        run.continue_drain_if_pending();
    }
}

async fn drain_ready(input: &mpsc::Sender<pb::RunInferenceClientMessage>, inbox: &mut AppendInbox) {
    while inbox.pending.contains_key(&inbox.next) {
        let Ok(permit) = input.reserve().await else {
            // The caller's own `seqno` was already delivered (e.g.
            // `FinishRun`) and a trailing frame (such as `ClientHeartbeat`)
            // had already been acked when buffered, so drop remaining buffered
            // frames without failing the caller.
            inbox.discard_payloads();
            break;
        };
        let expected = inbox.next;
        if let Some(queued) = inbox.pending.remove(&expected) {
            permit.send(queued);
            inbox.next = expected.saturating_add(1);
        }
    }
}

/// Cancels a local run and forgets its route when the subscription generation
/// still matches. Generation `0` is the never-subscribed handshake.
fn expire_local(
    state: &Mutex<HashMap<String, InferenceRoute>>,
    request_id: &str,
    run: &Arc<Run>,
    generation: u64,
) {
    if !run.idle_at(generation) {
        return;
    }
    run.shut_down();
    let mut routes = state.lock();
    if matches!(routes.get(request_id), Some(InferenceRoute::Local(current)) if Arc::ptr_eq(current, run))
    {
        routes.remove(request_id);
    }
}

fn never_subscribed(run: &Weak<Run>) -> bool {
    run.upgrade().is_some_and(|run| run.never_subscribed())
}

fn expire_upgraded(
    state: &Mutex<HashMap<String, InferenceRoute>>,
    request_id: &str,
    run: &Weak<Run>,
) {
    if let Some(run) = run.upgrade() {
        expire_local(state, request_id, &run, 0);
    }
}

async fn serve(
    context: ServeContext,
    mut input: mpsc::Receiver<pb::RunInferenceClientMessage>,
    cancellation: CancellationToken,
) {
    let ServeContext {
        output,
        providers,
        calls,
        run_id,
        conversation_id,
        model_id,
        model,
        auto_review_active,
        ask_question,
        subagent_mode,
        grok_side_call_models,
        knowledge,
        state,
        run,
    } = context;
    let handshake = tokio::time::sleep(RUN_HANDSHAKE_TIMEOUT);
    tokio::pin!(handshake);
    let models = providers.configured_models();
    let run_setup = RunSetup {
        run_id: &run_id,
        conversation_id: &conversation_id,
        model_id: &model_id,
        models: &models,
        model: model.as_ref(),
        auto_review_active,
        ask_question: &ask_question,
        subagent_mode,
        grok_side_call_models: &grok_side_call_models,
    };
    let mut loop_state = LoopState {
        output: Arc::clone(&output),
        cancellation,
        invocations: Arc::new(Mutex::new(HashMap::new())),
        tasks: JoinSet::new(),
        exit: None,
        provider_call_index: 0,
        // The run learns its requested model (context window, reasoning effort,
        // fast tier, max_mode) from the client's `RunRequest` handshake.
        run_requested_model: None,
    };
    let mut heartbeat = tokio::time::interval(SERVER_HEARTBEAT_INTERVAL);
    heartbeat.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    // Consume the immediate tick at t=0 so `RunReady` is still emitted first.
    heartbeat.tick().await;
    loop {
        let message = tokio::select! {
            biased;
            () = loop_state.cancellation.cancelled() => {
                loop_state.exit = Some(RunExit::Disconnected);
                break;
            }
            () = handshake.as_mut(), if never_subscribed(&run) => {
                loop_state.exit = Some(RunExit::Disconnected);
                break;
            }
            _ = heartbeat.tick() => {
                emit_heartbeat(&output);
                continue;
            }
            message = input.recv() => message,
        };
        let Some(message) = message else {
            break;
        };
        if loop_state
            .handle(&run_setup, &providers, &calls, &knowledge, message)
            .await
        {
            break;
        }
    }
    loop_state.finish(input, &run).await;
    output.close();
    if never_subscribed(&run) {
        expire_upgraded(&state, &run_id, &run);
    }
}

/// How a Run's client loop ended, decided inside the loop and acted on once.
///
/// The variants are exclusive: `Finished` keeps live invocations running,
/// `Aborted` cancels them, and `Disconnected` closes the stream without an
/// end-of-stream marker the client can no longer receive.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RunExit {
    /// The client sent `FinishRun` and asked for a normal finish.
    Finished,
    /// The client sent `FinishRun` with `aborted`.
    Aborted,
    /// The client's stream went away before `FinishRun`.
    Disconnected,
}

impl RunExit {
    /// Whether the run's own invocations must be cancelled on the way out.
    fn cancels_invocations(self) -> bool {
        matches!(self, Self::Aborted | Self::Disconnected)
    }

    /// Whether the downstream stream still needs the end-of-stream marker.
    fn sends_end_stream(self) -> bool {
        self != Self::Disconnected
    }
}

/// Per-stream state owned by [`serve`]: the output hub, live invocations,
/// spawned tasks, and the requested model parameters from the run handshake.
struct LoopState {
    output: Arc<OutputHub>,
    cancellation: CancellationToken,
    invocations: Arc<Mutex<HashMap<String, CancellationToken>>>,
    tasks: JoinSet<()>,
    exit: Option<RunExit>,
    provider_call_index: u64,
    run_requested_model: Option<pb::InferenceRequestedModel>,
}

impl LoopState {
    /// Applies one client frame. Returns whether the run loop should stop.
    async fn handle(
        &mut self,
        setup: &RunSetup<'_>,
        providers: &ProviderStore,
        calls: &CallStore,
        knowledge: &KnowledgeService,
        message: pb::RunInferenceClientMessage,
    ) -> bool {
        use pb::run_inference_client_message::Message;
        match message.message {
            Some(Message::RunRequest(request)) => {
                let ready =
                    self.run_ready_message(setup, &request, knowledge.local_cursor_rules().await);
                emit(&self.output, ready);
                false
            }
            Some(Message::InvokeModel(invoke)) => {
                self.start_invocation(setup, providers, calls, setup.models, invoke)
                    .await;
                false
            }
            Some(Message::CancelInvocation(cancel)) => {
                self.cancel_invocation(&cancel.invocation_id);
                false
            }
            Some(Message::FinishRun(finish)) => {
                self.exit = Some(if finish.aborted {
                    RunExit::Aborted
                } else {
                    RunExit::Finished
                });
                true
            }
            Some(Message::ResolveSubagentModels(resolve)) => {
                emit(
                    &self.output,
                    pb::run_inference_server_message::Message::SubagentModelsResolved(
                        resolve_subagent_models(resolve, setup.models),
                    ),
                );
                false
            }
            Some(
                Message::ClientHeartbeat(_)
                | Message::AgentEvent(_)
                | Message::RunRequestLog(_)
                | Message::ClientFirstCallTimings(_),
            )
            | None => false,
        }
    }

    fn run_ready_message(
        &mut self,
        setup: &RunSetup<'_>,
        request: &pb::RunInferenceRunRequest,
        rules: Vec<agent::CursorRule>,
    ) -> pb::run_inference_server_message::Message {
        self.run_requested_model
            .clone_from(&request.requested_model);
        let requested_window = project::requested_context_window(request.requested_model.as_ref())
            .ok()
            .flatten();
        if requested_window.is_none() {
            tracing::info!(
                model_id = setup.model_id,
                "inference_context_window_unknown"
            );
        }
        let defaults = setup.run_ready_defaults(request);
        pb::run_inference_server_message::Message::RunReady(pb::RunInferenceRunReady {
            summarization: Some(run_ready::summarization_config(
                defaults.resolved_model.as_ref(),
                requested_window,
            )),
            prompt_model_metadata: Some(setup.prompt_model_metadata(request, requested_window)),
            non_file_rules: rules,
            ..defaults
        })
    }

    async fn start_invocation(
        &mut self,
        setup: &RunSetup<'_>,
        providers: &ProviderStore,
        calls: &CallStore,
        models: &[CatalogModel],
        invoke: pb::RunInferenceInvokeModel,
    ) {
        let id = invoke.invocation_id.clone();
        // Checked before `request`: a delta or compressed invocation carries
        // `delta_base` / `compressed_request` instead of field 2, so reporting
        // "request is missing" would misname the actual reason.
        //
        // Neither body can reach a client that honors `run_ready`: this loop
        // does not advertise `accepts_delta_invocations` or
        // `request_compression`, and the write direction is `BidiAppend` on
        // `127.0.0.1`, where compressed or delta bodies buy nothing over the
        // full request. Rejecting instead of decoding keeps the branch out of
        // the request path. See `docs/RUN_READY_PARITY.md` §C.
        if invoke.delta_base.is_some() || invoke.compressed_request.is_some() {
            invocation_error(
                &self.output,
                id,
                "RunInference delta or compressed requests are not supported",
            );
            return;
        }
        let Some(input) = invoke.request else {
            invocation_error(&self.output, id, "RunInference model request is missing");
            return;
        };
        let mut request = match project::project(
            &input,
            setup.model_id,
            self.run_requested_model.as_ref(),
            models,
            setup.subagent_mode,
        ) {
            Ok(request) => request,
            Err(error) => {
                invocation_error(&self.output, id, &error.to_string());
                return;
            }
        };
        project::apply_grok_side_call_override(
            &mut request,
            &input,
            setup.run_id,
            setup.grok_side_call_models,
            models,
        );
        let context_window_tokens = request.model.context_window_tokens;
        let cancellation = self.cancellation.child_token();
        self.invocations
            .lock()
            .insert(id.clone(), cancellation.clone());
        let recorder = start_recorder(setup, calls, &id, self.provider_call_index, &request).await;
        self.tasks.spawn(serve_invocation(InvocationJob {
            providers: providers.clone(),
            output: Arc::clone(&self.output),
            invocations: Arc::clone(&self.invocations),
            cancellation,
            recorder,
            invocation: ModelInvocation {
                call_id: id,
                run_id: setup.run_id.to_owned(),
                conversation_id: setup.conversation_id.to_owned(),
                provider_call_index: self.provider_call_index,
                request,
            },
            context_window_tokens,
            subagent_mode: setup.subagent_mode,
        }));
        self.provider_call_index += 1;
    }

    fn cancel_invocation(&self, id: &str) {
        if let Some(token) = self.invocations.lock().remove(id) {
            token.cancel();
        }
    }

    fn cancel_all(&self) {
        for (_, token) in self.invocations.lock().drain() {
            token.cancel();
        }
    }

    /// Closes the write side before waiting for unfinished invocations.
    async fn finish(
        mut self,
        input: mpsc::Receiver<pb::RunInferenceClientMessage>,
        run: &Weak<Run>,
    ) {
        let exit = self.exit.unwrap_or(RunExit::Disconnected);
        if exit.cancels_invocations() {
            self.cancel_all();
        }
        Run::close_input(run, input).await;
        while let Some(joined) = self.tasks.join_next().await {
            if let Err(error) = joined
                && !error.is_cancelled()
            {
                tracing::warn!(%error, "a RunInference invocation panicked");
            }
        }
        if self.output.lagged() > 0 {
            // A reader fell so far behind that frames were dropped; the run is
            // not a complete delivery, so do not mark the stream complete.
            tracing::warn!(
                lagged = self.output.lagged(),
                "dropped a lagging RunInference subscriber; output is incomplete"
            );
            return;
        }
        if exit.sends_end_stream() {
            self.output.emit(protocol::encode_end_stream());
        }
    }
}

/// The identity a Run carries into every invocation and into `RunReady`.
#[derive(Clone, Copy, Debug)]
struct RunSetup<'a> {
    run_id: &'a str,
    conversation_id: &'a str,
    model_id: &'a str,
    models: &'a [CatalogModel],
    model: Option<&'a LocalModel>,
    auto_review_active: bool,
    ask_question: &'a AskQuestionSettings,
    subagent_mode: SubagentMode,
    grok_side_call_models: &'a GrokSideCallModels,
}

impl RunSetup<'_> {
    /// The `RunReady` fields that do not depend on the client's request.
    fn run_ready_defaults(&self, request: &pb::RunInferenceRunRequest) -> pb::RunInferenceRunReady {
        let routed_model_display_name = self
            .model
            .map(|model| model.display_name.as_str())
            .filter(|name| !name.is_empty())
            .map(str::to_owned);
        pb::RunInferenceRunReady {
            resolved_model: Some(self.resolved_requested_model(request)),
            supports_self_summary: run_ready::SUPPORTS_SELF_SUMMARY,
            self_summary_flavor: Some(model_vendor::self_summary_flavor(self.model).into()),
            self_summary_include_transcript: true,
            routed_model_display_name,
            accepts_client_heartbeat: true,
            accepts_agent_events: true,
            accepts_aborted_finish: true,
            accepts_subagent_model_resolution: true,
            ..pb::RunInferenceRunReady::default()
        }
    }

    /// The model `RunReady` declares: this run's resolved identity, not the
    /// client's request verbatim.
    ///
    /// `begin` may have resolved a Task display name to a configured plugin
    /// hash, and the client keys every later `invoke_model`, tool RPC,
    /// attribution label and cache/delta comparison on this field. Only
    /// `model_id` is replaced: the parameters stay the client's selection
    /// (context window and reasoning effort) and `max_mode` is read back too.
    fn resolved_requested_model(
        &self,
        request: &pb::RunInferenceRunRequest,
    ) -> pb::InferenceRequestedModel {
        let mut resolved = request.requested_model.clone().unwrap_or_default();
        self.model_id.clone_into(&mut resolved.model_id);
        resolved
    }

    /// Prompt-model metadata for the client's local prompt/tool assembly.
    ///
    /// `vendor` and `prompt_version` are folded to allowlisted labels by
    /// `model_vendor`. Read tool schemas and tool-set shape follow from them,
    /// not from the plugin's `protocol`, so the provider wire format is
    /// untouched. See `docs/protocol/cursor-prompt-model-metadata.md` §10.
    ///
    /// `prompt_version` only derives the two families the client maps itself —
    /// `haiku` for Claude Haiku's own read schema, `cursor-0226` for Cursor's
    /// Composer / Matterhorn slugs and the Grok product prompts — and keeps
    /// this loop's neutral `latest` otherwise. See §9.5.
    ///
    /// The Composer family bits (`is_composer_matterhorn` and friends) stay
    /// off: the client reads them as "use Cursor's DSV3 prompt and tool
    /// shape", which would replace this loop's prompt, tool names and MCP
    /// handling at once. See `docs/protocol/cursor-prompt-model-metadata.md`
    /// §9 for the full switch set and why it cannot be enabled per field.
    ///
    /// Generation bits (`is_opus55`, `is_sonnet45`, `is_gemini3`, `is_gpt51`,
    /// …) are derived from the same stable model name as `vendor`. The client
    /// copies them from the wire and never reverse-engineers the id, so a
    /// Claude Opus 5.5 that only set `is_claude_4x` would skip the Opus 5.5
    /// prompt paragraphs. `reasoning_effort` stays unset: it is not in the
    /// upstream capture, only `is_opus48` / `is_fable5` / `is_fruitcake`
    /// consume it, and filling it from a request parameter would move the
    /// prefix when the effort slider changes. See §D / §6.
    ///
    /// `estimated_cache_ttl_ms` stays unset: it only rewrites the `Await` tool
    /// description's wait-slice advice, and a wrong value would claim a
    /// provider cache window this loop cannot guarantee (the window comes from
    /// the gateway, not the plugin's `LocalModel`). `disableBackgroundTaskFollowUp`
    /// is advertised as `false` (the managed-local fallback), so the client
    /// uses the notify-first Await description; without a TTL it still falls
    /// back to the generic `60–270s` slices. See §11.
    ///
    /// `persona` and `self_identity_name` are constants. With
    /// `use_dsv3_harness` off the client takes its unified config, which reads
    /// only `self_identity_name` for the "powered by …" line and never reads
    /// `persona`; `persona` stays `auto` so it would still pass the client's
    /// `KNOWN_PERSONAS` filter if the DSV3 branch were ever enabled. Neither
    /// value is derived from the model, so the prefix stays put. See §12.
    fn prompt_model_metadata(
        &self,
        request: &pb::RunInferenceRunRequest,
        context_window_tokens: Option<u64>,
    ) -> pb::RunInferencePromptModelMetadata {
        let identity = model_vendor::identity(self.model);
        pb::RunInferencePromptModelMetadata {
            vendor: identity.vendor.into(),
            prompt_version: identity.prompt_version.into(),
            is_claude_4x: identity.claude,
            is_sonnet4: identity.sonnet,
            is_sonnet45: identity.sonnet45,
            is_opus45: identity.opus45,
            is_opus46: identity.opus46,
            is_opus48: identity.opus48,
            is_opus5: identity.opus5,
            is_opus55: identity.opus55,
            is_gemini3: identity.gemini3,
            is_gpt5_family: identity.gpt5,
            is_gpt5: identity.gpt5,
            is_gpt51: identity.gpt51,
            is_gpt52: identity.gpt52,
            is_gpt56: identity.gpt56,
            // Dead field on this path: `use_dsv3_harness` is false, so the
            // client's unified config never reads it. See §12.
            persona: "auto".into(),
            self_identity_name: "Cursor".into(),
            agent_token_limit: context_window_tokens.and_then(saturating::option_i32_from_u64),
            agent_mode_configs: agent_mode_configs(self.ask_question),
            use_new_plan_mode_prompts: Some(false),
            // These two only take effect once `promptConfig` exists, which the
            // non-empty `feature_flags` above guarantees. If left at the proto
            // default (`false`) the client would drop the `   12|` line-number
            // prefix from Read results, a regression from the old
            // `promptConfig === undefined` default of `true`. Sparse numbering
            // matches upstream (one number every 10 lines). See A2 and §3.1.
            enable_line_numbers: true,
            use_sparse_read_line_numbers: true,
            // Repeated-message nudge: same values upstream sends (2 / 10 / true).
            // See A3.
            loop_nudge: Some(pb::RunInferenceLoopNudgeConfig {
                min_repetitions: 2,
                min_message_length: 10,
                inject_reminder: true,
            }),
            ask_question_config: Some(pb::RunInferenceAskQuestionConfig {
                tool_name: "AskQuestion".into(),
                auto_reject_first: self.ask_question.auto_reject_first,
            }),
            subagent_model_config: Some(run_ready::subagent_model_config(
                self.model_id,
                self.models,
                request,
            )),
            feature_flags: run_ready::prompt_feature_flags(self.ask_question, self.subagent_mode),
            smart_mode_classifier_mode: self.auto_review_active.then_some(true),
            smart_mode_classifier_shadow_mode: self.auto_review_active.then_some(false),
            smart_mode_classifier_invoked_files: self.auto_review_active.then_some(true),
            // `is_composer_matterhorn` and the rest of the Composer family bits
            // are left to `Default` (false) on purpose; see the doc comment on
            // this method and `docs/protocol/cursor-prompt-model-metadata.md` §9.
            // `estimated_cache_ttl_ms` stays unset on purpose (same file §11).
            ..Default::default()
        }
    }
}

/// The `RunReady` prompt-model metadata and summarization builders live in
/// `run_ready`; this module keeps the stream ownership, invocation loop and
/// handshake wiring.
fn overflow_response(message: &str) -> Option<pb::InferenceStreamResponse> {
    overflow::is_context_overflow(message).then(|| {
        stream_response(pb::inference_stream_response::Response::Error(
            pb::InferenceStreamError {
                message: message.into(),
                code: "context_length_exceeded".into(),
                is_input_token_limit_error: true,
                error_type: pb::InferenceStreamErrorType::InputTokenLimit.into(),
                ..Default::default()
            },
        ))
    })
}

fn resolve_subagent_models(
    resolve: pb::RunInferenceResolveSubagentModels,
    models: &[CatalogModel],
) -> pb::RunInferenceSubagentModelsResolved {
    let byok = byok_models(models);
    let resolved = resolve
        .requested_models
        .iter()
        .map(|requested| {
            let hash = if byok.iter().any(|model| model.hash == requested) {
                Some(requested.clone())
            } else {
                subagent_models::resolve(&byok, requested)
                    .ok()
                    .map(str::to_owned)
                    .filter(|hash| byok.iter().any(|model| model.hash == hash))
            };
            pb::RunInferenceResolvedSubagentModel {
                requested: requested.clone(),
                resolved_slug: hash,
                policy: None,
            }
        })
        .collect();
    pb::RunInferenceSubagentModelsResolved {
        resolution_id: resolve.resolution_id,
        models: resolved,
    }
}

/// Everything one background invocation task needs, bundled so the spawn site
/// and the task agree on one shape instead of seven positional arguments.
struct InvocationJob {
    providers: ProviderStore,
    output: Arc<OutputHub>,
    invocations: Arc<Mutex<HashMap<String, CancellationToken>>>,
    cancellation: CancellationToken,
    recorder: CallRecorder,
    invocation: ModelInvocation,
    context_window_tokens: Option<u64>,
    subagent_mode: SubagentMode,
}

async fn serve_invocation(job: InvocationJob) {
    let InvocationJob {
        providers,
        output,
        invocations,
        cancellation,
        recorder,
        invocation,
        context_window_tokens,
        subagent_mode,
    } = job;
    let id = invocation.call_id.clone();
    let model = invocation.request.model.model_id.clone();
    let _cancel_on_drop = recorder.cancel_on_drop();
    let mut stream =
        providers.stream_model(invocation, cancellation.clone(), Some(recorder.clone()));
    let mut encoder = ResponseEncoder::with_subagent_mode(
        model,
        format!("msg_{}", uuid::Uuid::new_v4()),
        subagent_mode,
    );
    let mut error = None;
    // One invocation response per provider event except usage, which sends a
    // pair; the sender is captured once so a stream of deltas allocates nothing.
    let mut send = |response: pb::InferenceStreamResponse| {
        emit(
            &output,
            pb::run_inference_server_message::Message::InvocationResponse(
                pb::RunInferenceInvocationResponse {
                    invocation_id: id.clone(),
                    response: Some(response),
                },
            ),
        );
    };
    while let Some(next) = tokio::select! {
        () = cancellation.cancelled() => None,
        next = stream.next() => next,
    } {
        match next {
            Ok(event) => {
                recorder.event(&event).await;
                encoder.push(&event, context_window_tokens, &mut send);
            }
            Err(value) => {
                let message = value.to_string();
                if let Some(response) = overflow_response(&message) {
                    send(response);
                }
                recorder.failed(&value).await;
                error = Some(message);
                break;
            }
        }
    }
    if !recorder.is_finished() {
        if cancellation.is_cancelled() {
            recorder.cancelled().await;
        } else {
            let ended = Error::Provider("provider stream ended without Done".into());
            recorder.failed(&ended).await;
            if error.is_none() {
                error = Some(ended.to_string());
            }
        }
    }
    invocations.lock().remove(&id);
    // The canonical message goes out before `invocation_end`: the client
    // resolves the invocation when it sees either, and a message that arrived
    // after the end frame would be dropped. A failed or cancelled invocation
    // sends none, so the client keeps its own error handling.
    if error.is_none()
        && let Some(info) = encoder.finish()
    {
        send(stream_response(
            pb::inference_stream_response::Response::ResponseInfo(info),
        ));
    }
    let message = pb::RunInferenceInvocationEnd {
        invocation_id: id,
        error: error.map(|message| pb::RunInferenceInvocationError {
            code: INVOCATION_CODE_INTERNAL,
            message,
            ..Default::default()
        }),
        ..Default::default()
    };
    emit(
        &output,
        pb::run_inference_server_message::Message::InvocationEnd(message),
    );
}

fn invocation_error(output: &OutputHub, id: String, message: &str) {
    emit(
        output,
        pb::run_inference_server_message::Message::InvocationEnd(pb::RunInferenceInvocationEnd {
            invocation_id: id,
            error: Some(pb::RunInferenceInvocationError {
                code: INVOCATION_CODE_INVALID_ARGUMENT,
                message: message.into(),
                ..Default::default()
            }),
            ..Default::default()
        }),
    );
}

fn emit(output: &OutputHub, message: pb::run_inference_server_message::Message) {
    let message = pb::RunInferenceServerMessage {
        message: Some(message),
    };
    if let Ok(frame) = protocol::encode_message(&message) {
        output.emit(frame);
    }
}

fn emit_heartbeat(output: &OutputHub) {
    let message = pb::RunInferenceServerMessage {
        message: Some(pb::run_inference_server_message::Message::Heartbeat(
            pb::RunInferenceHeartbeat::default(),
        )),
    };
    if let Ok(frame) = protocol::encode_message(&message) {
        output.emit_live(&frame);
    }
}

/// Decodes one `BidiAppend` payload into the client message it carries.
pub(crate) fn decode_append(data: &[u8]) -> Result<pb::RunInferenceClientMessage> {
    pb::RunInferenceClientMessage::decode(data).map_err(Error::from)
}

async fn start_recorder(
    setup: &RunSetup<'_>,
    store: &CallStore,
    call_id: &str,
    provider_call_index: u64,
    request: &crate::model::ModelRequest,
) -> CallRecorder {
    let request_url = provider_request_url(&request.model.model_id);
    let display_name = request
        .model
        .display_name
        .clone()
        .or_else(|| setup.model.map(|model| model.display_name.clone()))
        .unwrap_or_else(|| request_url.model.clone());
    CallRecorder::start(
        store.clone(),
        NewLlmCall {
            call_id: call_id.into(),
            run_id: setup.run_id.into(),
            conversation_id: setup.conversation_id.into(),
            provider_call_index: saturating::i64_from_u64(provider_call_index),
            model_hash: request.model.model_id.clone(),
            provider_type: request_url.provider.clone(),
            provider_url: request_url.url.clone(),
            request_type: request_url.provider.clone(),
            request_url: request_url.url,
            model_id: request_url.model,
            display_name,
            reasoning_effort: request.model.reasoning.effort().map(str::to_owned),
            fast: request.model.latency == ModelLatency::Fast,
            message_count: request.history.len(),
            tool_count: request.prompt.tools.len(),
            detailed: false,
        },
    )
    .await
}

#[cfg(test)]
mod auto_review_tests;
#[cfg(test)]
mod provider_tests;
#[cfg(test)]
mod tests;
