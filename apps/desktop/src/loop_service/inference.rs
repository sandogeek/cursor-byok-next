//! Owns one client-loop inference stream per Cursor request ID.

use std::{
    collections::HashMap,
    future::Future,
    sync::{Arc, Weak},
};

use bytes::Bytes;
use futures_util::StreamExt;
use parking_lot::Mutex;
use prost::Message;
use tokio::{
    sync::{Mutex as AsyncMutex, Notify, mpsc},
    task::JoinSet,
};
use tokio_util::sync::CancellationToken;

use crate::{
    Error, Result,
    calls::{CallRecorder, CallStore, NewLlmCall, plugin_request_url},
    loop_service::{
        handshake::agent_mode_configs,
        knowledge::KnowledgeService,
        model_vendor::{self, LocalModel},
        output::OutputHub,
        overflow, project, run_ready,
        subagent_models::{self, ByokModel},
    },
    model::{ModelInvocation, ModelLatency, Usage},
    plugins::{ADAPTER_ID_PREFIX, PluginHost, PluginModelDescriptor},
    protocol::{
        self,
        proto::{agent::v1 as agent, inference::v1 as pb},
    },
    provider::ModelEvent,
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
/// The `RunInferenceInvocationError` codes Cursor reads: 13 is an internal
/// failure, 3 is a rejected argument, matching gRPC's own numbering.
const INVOCATION_CODE_INTERNAL: i32 = 13;
const INVOCATION_CODE_INVALID_ARGUMENT: i32 = 3;

#[derive(Clone)]
pub(crate) struct InferenceService {
    state: Arc<Mutex<HashMap<String, InferenceRoute>>>,
    changed: Arc<Notify>,
    plugins: PluginHost,
    knowledge: KnowledgeService,
    calls: CallStore,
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

/// One client-loop inference run: its input channel, output hub, sequence counter, subscriptions and cancellation.
pub(crate) struct Run {
    input: mpsc::Sender<pb::RunInferenceClientMessage>,
    output: Arc<OutputHub>,
    next_seqno: AsyncMutex<i64>,
    subscriptions: Mutex<Subscriptions>,
    cancellation: CancellationToken,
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
        let mut subscriptions = self.run.subscriptions.lock();
        subscriptions.active -= 1;
        if subscriptions.active != 0 {
            return;
        }
        let generation = subscriptions.generation;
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
    plugins: PluginHost,
    calls: CallStore,
    run_id: String,
    conversation_id: String,
    model_id: String,
    model: Option<LocalModel>,
    knowledge: KnowledgeService,
    state: Arc<Mutex<HashMap<String, InferenceRoute>>>,
    run: Weak<Run>,
}

impl InferenceService {
    /// The service over the plugin host, the rule store and the call log.
    pub fn new(plugins: PluginHost, knowledge: KnowledgeService, calls: CallStore) -> Self {
        Self {
            state: Arc::new(Mutex::new(HashMap::new())),
            changed: Arc::new(Notify::new()),
            plugins,
            knowledge,
            calls,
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
        let deadline = tokio::time::sleep(RUN_HANDSHAKE_TIMEOUT);
        tokio::pin!(deadline);
        loop {
            let changed = self.changed.notified();
            tokio::pin!(changed);
            changed.as_mut().enable();
            if let Some(route) = self.route(request_id) {
                return Ok(route);
            }
            tokio::select! {
                biased;
                () = changed => {}
                () = deadline.as_mut() => {
                    if let Some(route) = self.route(request_id) {
                        return Ok(route);
                    }
                    return Err(Error::Timeout(format!(
                        "RunInferenceSSE waited for BidiAppend route {request_id} for {}s",
                        RUN_HANDSHAKE_TIMEOUT.as_secs()
                    )));
                }
            }
        }
    }

    /// Records the route for a run's first message, starting a local run when
    /// the model is a plugin model.
    ///
    /// # Errors
    ///
    /// Fails when `message` does not start a run, when the model id or
    /// conversation id is missing, or when the plugin host cannot resolve the
    /// model.
    pub async fn begin(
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
        let configured = self.plugins.model(model_id).await?;
        let (model_id, configured) = match configured {
            Some(config) => (model_id.to_string(), Some(config)),
            None => match self.resolve_by_display_name(model_id).await? {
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
        let local = configured.is_some() || model_id.starts_with(ADAPTER_ID_PREFIX);
        let route = if local {
            tracing::info!(
                request_id,
                model_id,
                "routing Cursor RunInference to BYOK provider"
            );
            let (sender, receiver) = mpsc::channel(RUN_INPUT_QUEUE_FRAMES);
            let output = Arc::new(OutputHub::new());
            let run = Arc::new(Run {
                input: sender,
                output: Arc::clone(&output),
                next_seqno: AsyncMutex::new(0),
                subscriptions: Mutex::default(),
                cancellation: CancellationToken::new(),
            });
            tokio::spawn(serve(
                ServeContext {
                    output,
                    plugins: self.plugins.clone(),
                    calls: self.calls.clone(),
                    run_id: request_id.into(),
                    conversation_id: request.conversation_id.clone(),
                    model_id: model_id.into(),
                    model: configured.map(|model| LocalModel {
                        display_name: model.display_name,
                        model_id: model.model_id,
                        provider_type: model.provider_type,
                    }),
                    knowledge: self.knowledge.clone(),
                    state: Arc::clone(&self.state),
                    run: Arc::downgrade(&run),
                },
                receiver,
                run.cancellation.clone(),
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
        let mut state = self.state.lock();
        let route = state.entry(request_id.to_owned()).or_insert(route).clone();
        drop(state);
        self.changed.notify_waiters();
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
        let mut subscriptions = run.subscriptions.lock();
        subscriptions.active += 1;
        subscriptions.generation += 1;
        drop(subscriptions);
        (
            run.output.subscribe(),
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

    async fn resolve_by_display_name(
        &self,
        requested: &str,
    ) -> Result<Option<PluginModelDescriptor>> {
        let models = self.plugins.configured_models().await;
        let hash = {
            let byok = byok_models(&models);
            match subagent_models::resolve(&byok, requested) {
                Ok(hash) => hash.to_owned(),
                Err(_) => return Ok(None),
            }
        };
        Ok(models.into_iter().find(|model| model.id == hash))
    }
}

/// The borrowed view [`subagent_models::resolve`] needs, so resolving a Task
/// model clones no descriptors.
fn byok_models(models: &[PluginModelDescriptor]) -> Vec<ByokModel<'_>> {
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
    /// Appends one client message in sequence order.
    ///
    /// The sequence number is checked and advanced around the send, so two
    /// appends cannot observe the same `next` value. The lock is released once
    /// the send completes: nothing after it touches the counter.
    pub async fn append(&self, seqno: i64, message: pb::RunInferenceClientMessage) -> Result<()> {
        let mut next = self.next_seqno.lock().await;
        if seqno < *next {
            return Ok(());
        }
        if seqno != *next {
            return Err(Error::Protocol(format!(
                "RunInference append sequence {seqno} differs from expected {}",
                *next
            )));
        }
        let sent = self.input.send(message).await;
        // Advance even when the receiver is gone: the sequence stays consistent
        // with what the client believes it appended.
        *next += 1;
        sent.map_err(|_| Error::Protocol("RunInference stream has ended".into()))
    }

    fn never_subscribed(&self) -> bool {
        let subscriptions = self.subscriptions.lock();
        subscriptions.active == 0 && subscriptions.generation == 0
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
    let expired = {
        let subscriptions = run.subscriptions.lock();
        subscriptions.active == 0 && subscriptions.generation == generation
    };
    if !expired {
        return;
    }
    run.cancellation.cancel();
    run.output.close();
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
        plugins,
        calls,
        run_id,
        conversation_id,
        model_id,
        model,
        knowledge,
        state,
        run,
    } = context;
    let handshake = tokio::time::sleep(RUN_HANDSHAKE_TIMEOUT);
    tokio::pin!(handshake);
    let Some(models) = load_models(
        &plugins,
        &cancellation,
        handshake.as_mut(),
        &state,
        &run_id,
        &run,
    )
    .await
    else {
        return;
    };
    let run_setup = RunSetup {
        run_id: &run_id,
        conversation_id: &conversation_id,
        model_id: &model_id,
        models: &models,
        model: model.as_ref(),
    };
    let mut loop_state = LoopState {
        output: Arc::clone(&output),
        cancellation,
        invocations: Arc::new(Mutex::new(HashMap::new())),
        tasks: JoinSet::new(),
        exit: None,
        provider_call_index: 0,
        // A plugin model carries no context-window figure: the run learns it
        // solely from the client's requested model when available.
        run_context_window: None,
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
            .handle(&run_setup, &plugins, &calls, &knowledge, message)
            .await
        {
            break;
        }
    }
    let exit = loop_state.exit.unwrap_or(RunExit::Disconnected);
    if exit.cancels_invocations() {
        loop_state.cancel_all();
    }
    loop_state.finish(exit).await;
    output.close();
    if never_subscribed(&run) {
        expire_upgraded(&state, &run_id, &run);
    }
}

/// Loads the plugin catalog, or expires an unsubscribed run if the handshake
/// deadline or cancellation wins first.
async fn load_models(
    plugins: &PluginHost,
    cancellation: &CancellationToken,
    handshake: impl Future<Output = ()>,
    state: &Mutex<HashMap<String, InferenceRoute>>,
    run_id: &str,
    run: &Weak<Run>,
) -> Option<Vec<PluginModelDescriptor>> {
    tokio::select! {
        biased;
        models = plugins.configured_models() => Some(models),
        () = cancellation.cancelled() => {
            expire_upgraded(state, run_id, run);
            None
        }
        () = handshake, if never_subscribed(run) => {
            expire_upgraded(state, run_id, run);
            None
        }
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
/// spawned tasks, and the context window the client asked for.
struct LoopState {
    output: Arc<OutputHub>,
    cancellation: CancellationToken,
    invocations: Arc<Mutex<HashMap<String, CancellationToken>>>,
    tasks: JoinSet<()>,
    exit: Option<RunExit>,
    provider_call_index: u64,
    run_context_window: Option<u64>,
}

impl LoopState {
    /// Applies one client frame. Returns whether the run loop should stop.
    async fn handle(
        &mut self,
        setup: &RunSetup<'_>,
        plugins: &PluginHost,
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
                self.start_invocation(setup, plugins, calls, setup.models, invoke)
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
        let requested_window = project::requested_context_window(request.requested_model.as_ref())
            .ok()
            .flatten();
        self.run_context_window = requested_window;
        if self.run_context_window.is_none() {
            tracing::info!(
                model_id = setup.model_id,
                "inference_context_window_unknown"
            );
        }
        let defaults = setup.run_ready_defaults(request);
        pb::run_inference_server_message::Message::RunReady(pb::RunInferenceRunReady {
            summarization: Some(run_ready::summarization_config(
                defaults.resolved_model.as_ref(),
                self.run_context_window,
            )),
            prompt_model_metadata: Some(
                setup.prompt_model_metadata(request, self.run_context_window),
            ),
            non_file_rules: rules,
            ..defaults
        })
    }

    async fn start_invocation(
        &mut self,
        setup: &RunSetup<'_>,
        plugins: &PluginHost,
        calls: &CallStore,
        models: &[PluginModelDescriptor],
        invoke: pb::RunInferenceInvokeModel,
    ) {
        let id = invoke.invocation_id.clone();
        let Some(request) = invoke.request else {
            invocation_error(&self.output, id, "RunInference model request is missing");
            return;
        };
        if invoke.delta_base.is_some() || invoke.compressed_request.is_some() {
            invocation_error(
                &self.output,
                id,
                "RunInference delta or compressed requests are not supported",
            );
            return;
        }
        let request =
            match project::project(&request, setup.model_id, self.run_context_window, models) {
                Ok(request) => request,
                Err(error) => {
                    invocation_error(&self.output, id, &error.to_string());
                    return;
                }
            };
        let context_window_tokens = request.model.context_window_tokens;
        let cancellation = self.cancellation.child_token();
        self.invocations
            .lock()
            .insert(id.clone(), cancellation.clone());
        let recorder = start_recorder(setup, calls, &id, self.provider_call_index, &request).await;
        self.tasks.spawn(serve_invocation(InvocationJob {
            plugins: plugins.clone(),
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

    /// Waits for every invocation, then closes the stream unless the client
    /// already went away.
    async fn finish(mut self, exit: RunExit) {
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
    models: &'a [PluginModelDescriptor],
    model: Option<&'a LocalModel>,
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
            supports_self_summary: true,
            routed_model_display_name,
            accepts_client_heartbeat: true,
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
    /// `estimated_cache_ttl_ms` stays unset: it only rewrites the `Await` tool
    /// description's wait-slice advice, and a wrong value would claim a
    /// provider cache window this loop cannot guarantee (the window comes from
    /// the gateway, not the plugin's `LocalModel`). Unset falls back to the
    /// generic `60–270s` guidance. The client reads it only when
    /// `disableBackgroundTaskFollowUp` is explicitly `false`; that flag is not
    /// among the ones advertised (see `prompt_feature_flags`), so it keeps the
    /// legacy description. See §11.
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
            is_gpt5_family: identity.gpt5,
            is_gpt5: identity.gpt5,
            // Dead field on this path: `use_dsv3_harness` is false, so the
            // client's unified config never reads it. See §12.
            persona: "auto".into(),
            self_identity_name: "Cursor".into(),
            agent_token_limit: context_window_tokens.and_then(saturating::option_i32_from_u64),
            agent_mode_configs: agent_mode_configs(),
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
                ..Default::default()
            }),
            subagent_model_config: Some(run_ready::subagent_model_config(
                self.model_id,
                self.models,
                request,
            )),
            feature_flags: run_ready::prompt_feature_flags(),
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
    models: &[PluginModelDescriptor],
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
    plugins: PluginHost,
    output: Arc<OutputHub>,
    invocations: Arc<Mutex<HashMap<String, CancellationToken>>>,
    cancellation: CancellationToken,
    recorder: CallRecorder,
    invocation: ModelInvocation,
    context_window_tokens: Option<u64>,
}

/// One tool call being streamed: the id and name arrive with the start event and
/// the arguments accumulate across the following deltas until the end event.
struct PendingToolCall {
    call_id: String,
    name: String,
    arguments: String,
}

async fn serve_invocation(job: InvocationJob) {
    let InvocationJob {
        plugins,
        output,
        invocations,
        cancellation,
        recorder,
        invocation,
        context_window_tokens,
    } = job;
    let id = invocation.call_id.clone();
    let _cancel_on_drop = recorder.cancel_on_drop();
    let mut stream = plugins.stream_model(invocation, cancellation.clone(), Some(recorder.clone()));
    let mut tool_calls = HashMap::<usize, PendingToolCall>::new();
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
                model_responses(event, &mut tool_calls, context_window_tokens, &mut send);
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
        }
    }
    invocations.lock().remove(&id);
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

/// Projects one provider event onto the invocation responses it produces.
///
/// Every event but usage maps to at most one response, so the responses are
/// handed to `send` instead of collected.
fn model_responses(
    event: ModelEvent,
    tool_calls: &mut HashMap<usize, PendingToolCall>,
    context_window_tokens: Option<u64>,
    send: &mut impl FnMut(pb::InferenceStreamResponse),
) {
    let Some(response) = single_response(event, tool_calls, context_window_tokens, send) else {
        return;
    };
    send(stream_response(response));
}

/// Maps one event onto the single response it produces, or `None` when the event
/// is a boundary marker or its usage pair was already handed to `send`.
fn single_response(
    event: ModelEvent,
    tool_calls: &mut HashMap<usize, PendingToolCall>,
    context_window_tokens: Option<u64>,
    send: &mut impl FnMut(pb::InferenceStreamResponse),
) -> Option<pb::inference_stream_response::Response> {
    use pb::inference_stream_response::Response;
    let response = match event {
        ModelEvent::Usage(usage) => {
            for response in usage_responses(usage, context_window_tokens) {
                send(response);
            }
            return None;
        }
        ModelEvent::TextDelta(text) => Response::TextPart(pb::InferenceTextStreamPart {
            text,
            is_final: false,
        }),
        ModelEvent::TextEnd => Response::TextPart(pb::InferenceTextStreamPart {
            text: String::new(),
            is_final: true,
        }),
        ModelEvent::ThinkingDelta(text) => {
            Response::ThinkingPart(pb::InferenceThinkingStreamPart {
                text,
                is_final: false,
                ..Default::default()
            })
        }
        ModelEvent::ThinkingEnd => Response::ThinkingPart(pb::InferenceThinkingStreamPart {
            text: String::new(),
            is_final: true,
            ..Default::default()
        }),
        ModelEvent::ThinkingSignature(signature) => {
            Response::ThinkingPart(pb::InferenceThinkingStreamPart {
                text: String::new(),
                signature: Some(signature),
                is_final: true,
                ..Default::default()
            })
        }
        ModelEvent::RedactedThinking(data) => {
            Response::ThinkingPart(pb::InferenceThinkingStreamPart {
                text: String::new(),
                redacted_data: Some(data),
                is_final: true,
                ..Default::default()
            })
        }
        ModelEvent::ToolCallStart {
            index,
            call_id,
            name,
        } => Response::ToolCallPart(tool_call_start(index, call_id, name, tool_calls)),
        ModelEvent::ToolCallArgumentsDelta { index, delta } => {
            Response::ToolCallPart(tool_call_arguments(index, delta, tool_calls)?)
        }
        ModelEvent::ToolCallEnd { index } => {
            Response::ToolCallPart(tool_call_end(index, tool_calls)?)
        }
        ModelEvent::Start { model_call_id } => {
            Response::InvocationId(pb::InferenceInvocationIdInfo {
                invocation_id: model_call_id,
            })
        }
        ModelEvent::TextStart
        | ModelEvent::ThinkingStart
        | ModelEvent::ProviderReplayState(_)
        | ModelEvent::Done(_) => return None,
    };
    Some(response)
}

fn tool_call_start(
    index: usize,
    call_id: String,
    name: String,
    tool_calls: &mut HashMap<usize, PendingToolCall>,
) -> pb::InferenceToolCallStreamPart {
    tool_calls.insert(
        index,
        PendingToolCall {
            call_id: call_id.clone(),
            name: name.clone(),
            arguments: String::new(),
        },
    );
    pb::InferenceToolCallStreamPart {
        tool_call_id: call_id,
        tool_name: name,
        args: String::new(),
        is_complete: false,
        tool_index: saturating::option_i32_from_usize(index),
        ..Default::default()
    }
}

fn tool_call_arguments(
    index: usize,
    delta: String,
    tool_calls: &mut HashMap<usize, PendingToolCall>,
) -> Option<pb::InferenceToolCallStreamPart> {
    let pending = tool_calls.get_mut(&index)?;
    pending.arguments.push_str(&delta);
    Some(pb::InferenceToolCallStreamPart {
        tool_call_id: pending.call_id.clone(),
        tool_name: String::new(),
        args: delta,
        is_complete: false,
        tool_index: saturating::option_i32_from_usize(index),
        ..Default::default()
    })
}

fn tool_call_end(
    index: usize,
    tool_calls: &mut HashMap<usize, PendingToolCall>,
) -> Option<pb::InferenceToolCallStreamPart> {
    let pending = tool_calls.remove(&index)?;
    Some(pb::InferenceToolCallStreamPart {
        tool_call_id: pending.call_id,
        tool_name: pending.name,
        args: pending.arguments,
        is_complete: true,
        tool_index: saturating::option_i32_from_usize(index),
        ..Default::default()
    })
}

fn usage_responses(
    usage: Usage,
    context_window_tokens: Option<u64>,
) -> [pb::InferenceStreamResponse; 2] {
    use pb::inference_stream_response::Response;
    let prompt_tokens = usage.context_input_tokens.or(usage.input_tokens);
    let completion_tokens = usage.output_tokens;
    let total_tokens = usage
        .total_tokens
        .or_else(|| match (prompt_tokens, completion_tokens) {
            (Some(prompt), Some(completion)) => Some(prompt.saturating_add(completion)),
            (Some(prompt), None) => Some(prompt),
            (None, Some(completion)) => Some(completion),
            (None, None) => None,
        });
    [
        stream_response(Response::Usage(pb::InferenceUsageInfo {
            prompt_tokens: saturating::i32_from_u64(prompt_tokens.unwrap_or_default()),
            completion_tokens: saturating::i32_from_u64(completion_tokens.unwrap_or_default()),
            total_tokens: total_tokens.map(saturating::i32_from_u64),
        })),
        stream_response(Response::ExtendedUsage(pb::InferenceExtendedUsageInfo {
            input_tokens: saturating::i32_from_u64(usage.input_tokens.unwrap_or_default()),
            output_tokens: saturating::i32_from_u64(usage.output_tokens.unwrap_or_default()),
            cache_read_tokens: saturating::i32_from_u64(
                usage.cache_read_tokens.unwrap_or_default(),
            ),
            cache_write_tokens: saturating::i32_from_u64(
                usage.cache_write_tokens.unwrap_or_default(),
            ),
            max_tokens: saturating::i32_from_u64(context_window_tokens.unwrap_or_default()),
            reasoning_tokens: usage.reasoning_tokens.map(saturating::i32_from_u64),
        })),
    ]
}

fn stream_response(
    response: pb::inference_stream_response::Response,
) -> pb::InferenceStreamResponse {
    pb::InferenceStreamResponse {
        response: Some(response),
        ..Default::default()
    }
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
    let request_url = plugin_request_url(&request.model.model_id);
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
mod tests {
    use super::*;

    /// Family bits follow the folded vendor rather than the model's name: a
    /// Claude model on an OpenAI-branded gateway is still Anthropic's tool
    /// shape, and no folded vendor may claim the Composer family.
    #[test]
    fn prompt_model_metadata_family_bits_follow_the_folded_vendor() {
        let cases = [
            ("magpie", "claude-sonnet-4.5", "Sonnet 4.5", true, false),
            ("openai", "claude-opus-5-5", "Opus 5.5", true, false),
            ("magpie", "gpt-5-codex", "GPT-5 Codex", false, true),
            ("google", "gemini-3-pro", "Gemini 3 Pro", false, false),
            ("xai", "grok-4.6", "Grok 4.6", false, false),
        ];
        for (provider_type, model_id, display_name, claude, gpt5) in cases {
            let local = LocalModel {
                display_name: display_name.into(),
                model_id: model_id.into(),
                provider_type: provider_type.into(),
            };
            let metadata = run_setup(Some(&local), &[])
                .prompt_model_metadata(&pb::RunInferenceRunRequest::default(), None);
            assert_eq!(metadata.is_claude_4x, claude, "{display_name}");
            assert_eq!(metadata.is_sonnet4, claude && model_id.contains("sonnet"));
            assert_eq!(metadata.is_gpt5, gpt5, "{display_name}");
            assert_eq!(metadata.is_gpt5_family, gpt5, "{display_name}");
        }
    }

    /// The client fails the whole run when `vendor` is not one it knows, so
    /// every plugin model must fold into an allowlisted label. The family is
    /// read from the provider type, the plugin's model id and the display name;
    /// anything unrecognised lands on `openai`, never `unknown`. The fold
    /// itself is `model_vendor::tests`; this locks the wire value and the
    /// prompt version it travels with.
    #[test]
    fn prompt_model_metadata_sends_allowlisted_vendors_and_prompt_versions() {
        let cases = [
            ("Anthropic", "Claude Opus 5.5", "latest"),
            ("Claude Sonnet", "Claude Sonnet 5.5", "latest"),
            ("claude-haiku-4.5", "Claude Haiku 4.5", "haiku"),
            ("Composer 2.5 Fast", "composer-2.5", "cursor-0226"),
            ("Vega", "vega-fast", "cursor-0226"),
            ("openai", "GPT-6 Astra", "latest"),
            ("google", "Gemini 3 Pro", "latest"),
            ("xai", "Grok 4.6", "cursor-0226"),
            ("zai", "GLM-5.3", "latest"),
            ("magpie", "DeepSeek V4.1", "latest"),
        ];
        for (model_id, display_name, prompt_version) in cases {
            let local = LocalModel {
                display_name: display_name.into(),
                model_id: model_id.into(),
                provider_type: "plugin".into(),
            };
            let metadata = run_setup(Some(&local), &[])
                .prompt_model_metadata(&pb::RunInferenceRunRequest::default(), None);
            assert!(
                ["anthropic", "openai", "google", "xai", "zai"].contains(&metadata.vendor.as_str()),
                "{display_name}: {} is outside the client allowlist",
                metadata.vendor
            );
            assert_eq!(metadata.prompt_version, prompt_version, "{display_name}");
            // A prompt version alone must not switch the client to Cursor's
            // DSV3 harness; see `docs/protocol/cursor-prompt-model-metadata.md` §9.
            assert!(!metadata.use_dsv3_harness, "{display_name}");
            assert!(!metadata.is_composer_matterhorn, "{display_name}");
        }
    }

    /// The client takes its unified config while `use_dsv3_harness` is off, and
    /// that config only reads `self_identity_name` for the "powered by …" line.
    /// `persona` must still be an allowlisted value in case the DSV3 branch is
    /// ever enabled, and both stay constant across models so the system prefix
    /// never moves. See `docs/protocol/cursor-prompt-model-metadata.md` §12.
    #[test]
    fn prompt_model_metadata_keeps_the_identity_fields_constant() {
        let models = [
            ("magpie", "deepseek-v4.1-flash", "DeepSeek V4.1 Flash"),
            ("anthropic", "claude-opus-5-5", "Claude Opus 5.5"),
            ("xai", "grok-4.6-fast", "Grok 4.6"),
            ("magpie", "matterhorn", "Matterhorn"),
            ("", "", ""),
        ];
        for (provider_type, model_id, display_name) in models {
            let local = LocalModel {
                display_name: display_name.into(),
                model_id: model_id.into(),
                provider_type: provider_type.into(),
            };
            let metadata = run_setup(Some(&local), &[])
                .prompt_model_metadata(&pb::RunInferenceRunRequest::default(), None);
            assert_eq!(metadata.persona, "auto", "{display_name}");
            assert_eq!(metadata.self_identity_name, "Cursor", "{display_name}");
        }
    }

    #[test]
    fn invocation_cancellation_propagates_from_the_run() {
        let run = CancellationToken::new();
        let invocation = run.child_token();
        assert!(!invocation.is_cancelled());
        run.cancel();
        assert!(invocation.is_cancelled());
    }

    #[tokio::test(start_paused = true)]
    async fn the_last_subscription_cancels_a_disconnected_run_after_its_grace_period() {
        let root = tempfile::tempdir().unwrap();
        let service = InferenceService::new(
            PluginHost::for_test(root.path()).unwrap(),
            KnowledgeService::with_root(root.path().join("rules")).unwrap(),
            CallStore::at(root.path().join("calls.db")),
        );
        let (sender, _receiver) = mpsc::channel(1);
        let run = Arc::new(Run {
            input: sender,
            output: Arc::new(OutputHub::new()),
            next_seqno: AsyncMutex::new(0),
            subscriptions: Mutex::default(),
            cancellation: CancellationToken::new(),
        });
        service
            .state
            .lock()
            .insert("run".into(), InferenceRoute::Local(Arc::clone(&run)));
        let (_receiver, subscription) = service.subscribe("run".into(), Arc::clone(&run));
        drop(subscription);
        tokio::task::yield_now().await;
        assert!(!run.cancellation.is_cancelled());
        let (_receiver, subscription) = service.subscribe("run".into(), Arc::clone(&run));
        tokio::time::advance(DISCONNECTED_RUN_GRACE).await;
        tokio::task::yield_now().await;
        assert!(
            !run.cancellation.is_cancelled(),
            "reconnecting must keep the run alive"
        );
        drop(subscription);
        tokio::task::yield_now().await;
        assert!(!run.cancellation.is_cancelled());
        tokio::time::advance(DISCONNECTED_RUN_GRACE).await;
        tokio::task::yield_now().await;
        assert!(run.cancellation.is_cancelled());
        assert!(run.output.is_closed());
        assert!(service.route("run").is_none());
    }

    #[tokio::test(start_paused = true)]
    async fn wait_route_times_out_when_no_bidi_append_arrives() {
        let root = tempfile::tempdir().unwrap();
        let service = InferenceService::new(
            PluginHost::for_test(root.path()).unwrap(),
            KnowledgeService::with_root(root.path().join("rules")).unwrap(),
            CallStore::at(root.path().join("calls.db")),
        );
        let mut waiting = std::pin::pin!(service.wait_route("missing"));
        tokio::select! {
            biased;
            result = &mut waiting => panic!("wait_route resolved too early: {result:?}"),
            () = tokio::task::yield_now() => {}
        }
        tokio::time::advance(RUN_HANDSHAKE_TIMEOUT).await;
        let error = waiting.await.expect_err("must time out");
        assert!(matches!(error, Error::Timeout(_)), "{error}");
    }

    #[tokio::test(start_paused = true)]
    async fn a_local_run_without_a_subscriber_expires_after_the_handshake() {
        let root = tempfile::tempdir().unwrap();
        let service = InferenceService::new(
            PluginHost::for_test(root.path()).unwrap(),
            KnowledgeService::with_root(root.path().join("rules")).unwrap(),
            CallStore::at(root.path().join("calls.db")),
        );
        let route = service
            .begin("orphaned", &plugin_run_message())
            .await
            .unwrap();
        let InferenceRoute::Local(run) = route else {
            panic!("plugin model must start a local run");
        };
        for _ in 0..8 {
            tokio::task::yield_now().await;
        }
        assert!(service.route("orphaned").is_some());
        assert!(!run.cancellation.is_cancelled());
        tokio::time::advance(RUN_HANDSHAKE_TIMEOUT).await;
        for _ in 0..32 {
            if run.cancellation.is_cancelled() && service.route("orphaned").is_none() {
                break;
            }
            tokio::task::yield_now().await;
        }
        assert!(run.cancellation.is_cancelled());
        assert!(run.output.is_closed());
        assert!(service.route("orphaned").is_none());
    }

    #[tokio::test(start_paused = true)]
    async fn subscribing_before_the_handshake_deadline_keeps_the_run() {
        let root = tempfile::tempdir().unwrap();
        let service = InferenceService::new(
            PluginHost::for_test(root.path()).unwrap(),
            KnowledgeService::with_root(root.path().join("rules")).unwrap(),
            CallStore::at(root.path().join("calls.db")),
        );
        let route = service
            .begin("subscribed", &plugin_run_message())
            .await
            .unwrap();
        let InferenceRoute::Local(run) = route else {
            panic!("plugin model must start a local run");
        };
        let (_receiver, subscription) = service.subscribe("subscribed".into(), Arc::clone(&run));
        tokio::time::advance(RUN_HANDSHAKE_TIMEOUT).await;
        tokio::task::yield_now().await;
        assert!(
            !run.cancellation.is_cancelled(),
            "an attached SSE stream must outlive the handshake deadline"
        );
        assert!(service.route("subscribed").is_some());
        drop(subscription);
    }

    #[tokio::test]
    async fn finishing_an_unsubscribed_run_forgets_its_route() {
        let root = tempfile::tempdir().unwrap();
        let service = InferenceService::new(
            PluginHost::for_test(root.path()).unwrap(),
            KnowledgeService::with_root(root.path().join("rules")).unwrap(),
            CallStore::at(root.path().join("calls.db")),
        );
        let route = service
            .begin("finished-unsubscribed", &plugin_run_message())
            .await
            .unwrap();
        let InferenceRoute::Local(run) = route else {
            panic!("plugin model must start a local run");
        };
        run.append(
            0,
            pb::RunInferenceClientMessage {
                message: Some(pb::run_inference_client_message::Message::FinishRun(
                    pb::RunInferenceFinishRun {
                        aborted: false,
                        ..Default::default()
                    },
                )),
            },
        )
        .await
        .unwrap();
        // The route is dropped by the spawned serve task only after its
        // one-time catalog scan (real async filesystem I/O) finishes. A fixed
        // count of `yield_now` turns spins without waiting for that I/O and
        // raced the scan under CI load, so poll against a real-time deadline
        // instead: it still fails the instant the route never drops.
        let dropped = tokio::time::timeout(std::time::Duration::from_secs(5), async {
            while service.route("finished-unsubscribed").is_some() {
                tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            }
        })
        .await;
        assert!(
            dropped.is_ok(),
            "an unsubscribed FinishRun must drop the route within 5s"
        );
        assert!(run.output.is_closed());
    }

    fn plugin_run_message() -> pb::RunInferenceClientMessage {
        pb::RunInferenceClientMessage {
            message: Some(pb::run_inference_client_message::Message::RunRequest(
                pb::RunInferenceRunRequest {
                    conversation_id: "conversation".into(),
                    requested_model: Some(pb::InferenceRequestedModel {
                        model_id: "plugin:dev.cursorbyoknext.plugins.magpie/magpie/missing/model"
                            .into(),
                        ..Default::default()
                    }),
                    ..Default::default()
                },
            )),
        }
    }

    const SERVED_MODEL_ID: &str = "plugin:dev.cursorbyoknext.plugins.magpie/magpie/missing/model";

    fn run_setup<'a>(
        model: Option<&'a LocalModel>,
        models: &'a [PluginModelDescriptor],
    ) -> RunSetup<'a> {
        RunSetup {
            run_id: "run",
            conversation_id: "conversation",
            model_id: SERVED_MODEL_ID,
            models,
            model,
        }
    }

    /// `resolved_model` is what the client copies into every later
    /// `invoke_model`, tool RPC and attribution label, so it must name the
    /// model this run serves. A Task call that named the model by display name
    /// still gets the configured plugin id back.
    #[test]
    fn run_ready_declares_the_served_model_not_the_requested_display_name() {
        let local = LocalModel {
            display_name: "Deepseek V4.1 Flash".into(),
            model_id: "deepseek-v4.1-flash".into(),
            provider_type: "magpie".into(),
        };
        let request = pb::RunInferenceRunRequest {
            requested_model: Some(pb::InferenceRequestedModel {
                model_id: "Deepseek V4.1 Flash".into(),
                max_mode: true,
                parameters: vec![
                    pb::InferenceModelParameterValue {
                        id: "context".into(),
                        value: "356k".into(),
                    },
                    pb::InferenceModelParameterValue {
                        id: "reasoning".into(),
                        value: "high".into(),
                    },
                ],
                built_in_model: false,
            }),
            ..Default::default()
        };
        let ready = run_setup(Some(&local), &[]).run_ready_defaults(&request);
        let resolved = ready.resolved_model.expect("RunReady must carry a model");
        assert_eq!(resolved.model_id, SERVED_MODEL_ID);
        // The client derives context window and reasoning effort from these
        // parameters, so resolving the id must not drop or rewrite them.
        assert_eq!(
            resolved.parameters,
            request.requested_model.unwrap().parameters
        );
        assert!(resolved.max_mode);
        assert_eq!(
            ready.routed_model_display_name.as_deref(),
            Some("Deepseek V4.1 Flash")
        );
    }

    /// A run must never answer `RunReady` without a model: the client treats a
    /// missing `resolved_model` as a failed attempt.
    #[test]
    fn run_ready_always_names_the_served_model() {
        let ready = run_setup(None, &[]).run_ready_defaults(&pb::RunInferenceRunRequest::default());
        assert_eq!(
            ready.resolved_model.map(|model| model.model_id),
            Some(SERVED_MODEL_ID.into())
        );
        assert!(ready.routed_model_display_name.is_none());
    }

    /// A plugin model can be named anything, including a Composer slug, so the
    /// family bits stay off no matter what the display name looks like. If
    /// any of them ever turns true the client switches to Cursor's DSV3
    /// prompt, tool names and MCP shape instead of this loop's.
    #[test]
    fn prompt_model_metadata_never_claims_a_composer_family() {
        let models = [
            "Composer 2.5 Fast",
            "composer-2-6",
            "Vega",
            "Grok 4.6",
            "Matterhorn",
        ];
        for display_name in models {
            let local = LocalModel {
                display_name: display_name.into(),
                model_id: format!("{display_name}-plugin-id"),
                provider_type: "plugin".into(),
            };
            let setup = run_setup(Some(&local), &[]);
            let request = pb::RunInferenceRunRequest::default();
            let metadata = setup.prompt_model_metadata(&request, Some(200_000));
            // `vendor` now follows the family, so assert the allowlist instead
            // of one label; the point here is the Composer bits stay off.
            assert!(
                ["anthropic", "openai", "google", "xai"].contains(&metadata.vendor.as_str()),
                "{display_name}: {} is outside the client allowlist",
                metadata.vendor
            );
            // The slug family does select the `cursor-0226` prompt version, but
            // that alone must not switch the client to Cursor's DSV3 harness.
            assert_eq!(metadata.prompt_version, "cursor-0226", "{display_name}");
            assert!(!metadata.is_composer1, "{display_name}");
            assert!(!metadata.is_composer15, "{display_name}");
            assert!(!metadata.is_composer2, "{display_name}");
            assert!(!metadata.is_composer_matterhorn, "{display_name}");
            assert!(!metadata.is_grok45_product_prompt, "{display_name}");
            assert!(!metadata.is_grok46_product_prompt, "{display_name}");
            assert!(!metadata.is_raw_training_slug, "{display_name}");
            assert!(!metadata.use_dsv3_harness, "{display_name}");
            // Remaining shape-changing flags must never ride along on a
            // Composer-named model: they would rewrite the prompt prefix or
            // swap to a different harness. `dynamicToolProfile` is advertised
            // on purpose (`final`); it is pinned in
            // `prompt_model_metadata_advertises_the_run_ready_flags`.
            for key in [
                "userMessageTimestamps",
                "disableBackgroundTaskFollowUp",
                "useMinimalHarness",
                "enableComposer2CustomUserRules",
            ] {
                assert!(
                    !metadata.feature_flags.contains_key(key),
                    "{display_name}: {key} decides tool and prompt shape too"
                );
            }
            // The handshake still names the served model, so this stays a
            // metadata-bit decision rather than a downgraded run.
            let ready = setup.run_ready_defaults(&request);
            assert!(ready.resolved_model.is_some(), "{display_name}");
        }
    }

    /// The advertised `feature_flags` map is what turns `promptConfig` on for
    /// the client (an empty map makes it skip `promptConfig` and render the
    /// verbose prompt). Pin the exact set: the shape-neutral bools plus
    /// `dynamicToolProfile: "final"`. See
    /// `docs/protocol/cursor-feature-flags.md` §3.
    #[test]
    fn prompt_model_metadata_advertises_the_run_ready_flags() {
        let local = LocalModel {
            display_name: "Deepseek V4.1 Flash".into(),
            model_id: "deepseek-v4.1-flash".into(),
            provider_type: "magpie".into(),
        };
        let setup = run_setup(Some(&local), &[]);
        let request = pb::RunInferenceRunRequest::default();
        let metadata = setup.prompt_model_metadata(&request, Some(200_000));

        let mut flags: Vec<&str> = metadata.feature_flags.keys().map(String::as_str).collect();
        flags.sort_unstable();
        assert_eq!(
            flags,
            [
                "compactShellDescription",
                "dynamicToolProfile",
                "enableReadToolNegativeOffset",
                "localAgentMarkdownImages",
                "promptContextUsageTree",
                "summarizationGrowthGuard",
            ]
        );
        for key in [
            "compactShellDescription",
            "enableReadToolNegativeOffset",
            "localAgentMarkdownImages",
            "promptContextUsageTree",
            "summarizationGrowthGuard",
        ] {
            assert_eq!(
                metadata.feature_flags[key].value,
                Some(pb::run_inference_flag_value::Value::BoolValue(true)),
                "{key} must be an explicit true"
            );
        }
        assert_eq!(
            metadata.feature_flags["dynamicToolProfile"].value,
            Some(pb::run_inference_flag_value::Value::StringValue(
                "final".into()
            )),
        );

        // `promptConfig` now exists, so the client reads these instead of its
        // `true / false` fallback. Pin them so a flag-less regression can't
        // silently strip Read line numbers.
        assert!(metadata.enable_line_numbers);
        assert!(metadata.use_sparse_read_line_numbers);
        let loop_nudge = metadata
            .loop_nudge
            .expect("loop_nudge is set with the flag");
        assert_eq!(loop_nudge.min_repetitions, 2);
        assert_eq!(loop_nudge.min_message_length, 10);
        assert!(loop_nudge.inject_reminder);
    }

    /// End to end over the local stream: the plugin id the run was started
    /// with wins over whatever display name the client puts in `RunRequest`.
    #[tokio::test]
    async fn a_run_ready_frame_names_the_plugin_id_the_run_serves() {
        let root = tempfile::tempdir().unwrap();
        let service = InferenceService::new(
            PluginHost::for_test(root.path()).unwrap(),
            KnowledgeService::with_root(root.path().join("rules")).unwrap(),
            CallStore::at(root.path().join("calls.db")),
        );
        let route = service
            .begin("display-name-run", &plugin_run_message())
            .await
            .unwrap();
        let InferenceRoute::Local(run) = route else {
            panic!("plugin model must start a local run");
        };
        let (mut receiver, subscription) =
            service.subscribe("display-name-run".into(), Arc::clone(&run));
        run.append(
            0,
            pb::RunInferenceClientMessage {
                message: Some(pb::run_inference_client_message::Message::RunRequest(
                    pb::RunInferenceRunRequest {
                        conversation_id: "conversation".into(),
                        requested_model: Some(pb::InferenceRequestedModel {
                            model_id: "Deepseek V4.1 Flash".into(),
                            ..Default::default()
                        }),
                        ..Default::default()
                    },
                )),
            },
        )
        .await
        .unwrap();
        let frame: pb::RunInferenceServerMessage =
            protocol::decode_unary(&receiver.recv().await.unwrap()).unwrap();
        let Some(pb::run_inference_server_message::Message::RunReady(ready)) = frame.message else {
            panic!("expected RunReady first");
        };
        assert_eq!(
            ready.resolved_model.map(|model| model.model_id),
            Some(SERVED_MODEL_ID.into())
        );
        drop(subscription);
    }

    #[tokio::test]
    async fn official_models_do_not_create_call_records() {
        let root = tempfile::tempdir().unwrap();
        let store = CallStore::at(root.path().join("calls.db"));
        let service = InferenceService::new(
            PluginHost::for_test(root.path()).unwrap(),
            KnowledgeService::with_root(root.path().join("rules")).unwrap(),
            store.clone(),
        );
        let route = service
            .begin(
                "official-run",
                &pb::RunInferenceClientMessage {
                    message: Some(pb::run_inference_client_message::Message::RunRequest(
                        pb::RunInferenceRunRequest {
                            conversation_id: "conversation".into(),
                            requested_model: Some(pb::InferenceRequestedModel {
                                model_id: "gpt-5".into(),
                                ..Default::default()
                            }),
                            ..Default::default()
                        },
                    )),
                },
            )
            .await
            .unwrap();
        assert!(matches!(route, InferenceRoute::Upstream));
        let snapshot = store.snapshot(200).await;
        assert_eq!(snapshot.calls, Vec::<crate::calls::LlmCallSummary>::new());
        assert_eq!(snapshot.storage.call_count, 0);
    }

    #[test]
    fn output_replays_until_close_then_releases_its_history() {
        let output = OutputHub::new();
        output.emit(Bytes::from_static(b"first"));
        let mut receiver = output.subscribe();
        assert_eq!(receiver.try_recv().unwrap(), Bytes::from_static(b"first"));
        output.close();
        assert!(output.is_closed());
        assert!(!output.has_history());
        assert!(receiver.try_recv().is_err());
        assert!(!output.emit(Bytes::from_static(b"late")));
    }

    #[tokio::test(start_paused = true)]
    async fn idle_run_emits_server_heartbeats_without_polluting_replay_history() {
        let root = tempfile::tempdir().unwrap();
        let service = InferenceService::new(
            PluginHost::for_test(root.path()).unwrap(),
            KnowledgeService::with_root(root.path().join("rules")).unwrap(),
            CallStore::at(root.path().join("calls.db")),
        );
        let route = service
            .begin(
                "heartbeat-run",
                &pb::RunInferenceClientMessage {
                    message: Some(pb::run_inference_client_message::Message::RunRequest(
                        pb::RunInferenceRunRequest {
                            conversation_id: "conversation".into(),
                            requested_model: Some(pb::InferenceRequestedModel {
                                model_id:
                                    "plugin:dev.cursorbyoknext.plugins.magpie/magpie/missing/model"
                                        .into(),
                                ..Default::default()
                            }),
                            ..Default::default()
                        },
                    )),
                },
            )
            .await
            .unwrap();
        let InferenceRoute::Local(run) = route else {
            panic!("plugin model must start a local run");
        };
        let (mut receiver, subscription) =
            service.subscribe("heartbeat-run".into(), Arc::clone(&run));
        run.append(
            0,
            pb::RunInferenceClientMessage {
                message: Some(pb::run_inference_client_message::Message::RunRequest(
                    pb::RunInferenceRunRequest {
                        conversation_id: "conversation".into(),
                        ..Default::default()
                    },
                )),
            },
        )
        .await
        .unwrap();
        let first = receiver.recv().await.unwrap();
        let first_msg: pb::RunInferenceServerMessage = protocol::decode_unary(&first).unwrap();
        let Some(pb::run_inference_server_message::Message::RunReady(ready)) = first_msg.message
        else {
            panic!("expected RunReady first");
        };
        assert!(ready.accepts_client_heartbeat);

        tokio::time::sleep(SERVER_HEARTBEAT_INTERVAL).await;
        let second = receiver.recv().await.unwrap();
        let second_msg: pb::RunInferenceServerMessage = protocol::decode_unary(&second).unwrap();
        assert!(matches!(
            second_msg.message,
            Some(pb::run_inference_server_message::Message::Heartbeat(_))
        ));

        // Heartbeats must stay ephemeral so reconnecting clients only replay real frames.
        let (mut late_receiver, late_subscription) =
            service.subscribe("heartbeat-run".into(), Arc::clone(&run));
        let replayed = late_receiver.try_recv().unwrap();
        let replayed_msg: pb::RunInferenceServerMessage =
            protocol::decode_unary(&replayed).unwrap();
        assert!(matches!(
            replayed_msg.message,
            Some(pb::run_inference_server_message::Message::RunReady(_))
        ));
        assert!(late_receiver.try_recv().is_err());

        run.append(
            1,
            pb::RunInferenceClientMessage {
                message: Some(pb::run_inference_client_message::Message::FinishRun(
                    pb::RunInferenceFinishRun {
                        aborted: false,
                        ..Default::default()
                    },
                )),
            },
        )
        .await
        .unwrap();
        drop(late_subscription);
        drop(subscription);
    }
}
