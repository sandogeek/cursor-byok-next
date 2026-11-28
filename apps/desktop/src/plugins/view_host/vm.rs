//! Isolated `QuickJS` UI VM for declarative plugin views.
//! Runs each open plugin view on its own OS thread with a 64 MiB heap ceiling,
//! 512 KiB stack, 10 s initial load budget, 2 s turn budget, and zero ambient
//! filesystem/network/host-module access.

use std::{
    cell::{Cell, RefCell},
    collections::{BTreeMap, HashMap},
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc as std_mpsc,
    },
    time::{Duration, Instant},
};

use rquickjs::{
    Context, Ctx, Function, Module, Promise, Runtime, Value,
    loader::{Loader, Resolver},
    module::Declared,
    promise::PromiseState,
};

use crate::plugins::{
    Error, Result,
    vm::{HeapAllocator, Timers, charged_now, install_globals},
};

pub(crate) const VIEW_HEAP_BYTES: usize = 64 << 20;
pub(crate) const VIEW_STACK_BYTES: usize = 512 * 1024;
pub(crate) const VIEW_LOAD_BUDGET: Duration = Duration::from_secs(10);
pub(crate) const VIEW_CALL_BUDGET: Duration = Duration::from_secs(2);
const CLOSE_BUDGET: Duration = Duration::from_millis(500);

/// Messages delivered from the host bridge into a running `QuickJS` UI VM.
pub(crate) enum VmInbound {
    Frame(String),
    CallReply {
        id: u64,
        result: std::result::Result<String, String>,
    },
    Close {
        view_id: String,
    },
}

/// Host callbacks supplied by `bridge` so `vm` never depends on `bridge`.
pub(crate) struct VmCallbacks {
    pub(crate) on_ready: Arc<dyn Fn() + Send + Sync>,
    pub(crate) on_error: Arc<dyn Fn(String, bool) + Send + Sync>,
    pub(crate) send_ui: Arc<dyn Fn(String) + Send + Sync>,
    pub(crate) call_host:
        Arc<dyn Fn(u64, String, String, std_mpsc::Sender<VmInbound>) + Send + Sync>,
}

/// Thread handle owning the `QuickJS` UI VM lifecycle.
pub(crate) struct UiVmHandle {
    sender: std_mpsc::Sender<VmInbound>,
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl UiVmHandle {
    pub(crate) fn clone_sender(&self) -> std_mpsc::Sender<VmInbound> {
        self.sender.clone()
    }

    pub(crate) fn send(&self, msg: VmInbound) {
        let _ = self.sender.send(msg);
    }

    pub(crate) fn close(&self, view_id: &str) {
        let _ = self.sender.send(VmInbound::Close {
            view_id: view_id.to_owned(),
        });
        self.stop.store(true, Ordering::Release);
    }
}

impl Drop for UiVmHandle {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            if let Ok(handle) = tokio::runtime::Handle::try_current() {
                handle.spawn_blocking(move || {
                    let _ = thread.join();
                });
            } else {
                let _ = thread.join();
            }
        }
    }
}

struct DenyLoader(Rc<RefCell<Option<String>>>);

impl DenyLoader {
    fn record_denied(&self, name: &str) {
        let safe = name
            .chars()
            .take(128)
            .map(|ch| {
                if ch == '/' || ch == '\\' || ch == ':' {
                    '_'
                } else {
                    ch
                }
            })
            .collect::<String>();
        *self.0.borrow_mut() = Some(safe);
    }
}

impl Resolver for DenyLoader {
    fn resolve<'js>(
        &mut self,
        _ctx: &Ctx<'js>,
        base: &str,
        name: &str,
        _attributes: Option<rquickjs::loader::ImportAttributes<'js>>,
    ) -> rquickjs::Result<String> {
        self.record_denied(name);
        Err(rquickjs::Error::new_resolving(base, name))
    }
}

impl Loader for DenyLoader {
    fn load<'js>(
        &mut self,
        _ctx: &Ctx<'js>,
        name: &str,
        _attributes: Option<rquickjs::loader::ImportAttributes<'js>>,
    ) -> rquickjs::Result<Module<'js, Declared>> {
        self.record_denied(name);
        Err(rquickjs::Error::new_loading(name))
    }
}

struct PendingHostCall<'js> {
    resolve: Function<'js>,
    reject: Function<'js>,
}

struct ViewVmState<'js> {
    waiting: RefCell<HashMap<u64, PendingHostCall<'js>>>,
    next_call_id: Cell<u64>,
    listeners: Rc<RefCell<BTreeMap<u64, Function<'js>>>>,
    next_listener_id: Rc<Cell<u64>>,
}

pub(crate) fn spawn_ui_vm(
    code: String,
    params_json: String,
    callbacks: VmCallbacks,
) -> Result<UiVmHandle> {
    let (sender, receiver) = std_mpsc::channel::<VmInbound>();
    let vm_sender = sender.clone();
    let stop = Arc::new(AtomicBool::new(false));
    let thread_stop = Arc::clone(&stop);

    let thread = std::thread::Builder::new()
        .name("plugin-ui-vm".into())
        .spawn(move || {
            if let Err(err) = run_ui_vm(
                &code,
                &params_json,
                &vm_sender,
                &receiver,
                &thread_stop,
                &callbacks,
            ) && !thread_stop.load(Ordering::Acquire)
            {
                (callbacks.on_error)(err.to_string(), true);
            }
            thread_stop.store(true, Ordering::Release);
        })?;

    Ok(UiVmHandle {
        sender,
        stop,
        thread: Some(thread),
    })
}

fn run_ui_vm(
    code: &str,
    params_json: &str,
    vm_sender: &std_mpsc::Sender<VmInbound>,
    receiver: &std_mpsc::Receiver<VmInbound>,
    stop: &Arc<AtomicBool>,
    callbacks: &VmCallbacks,
) -> Result<()> {
    let (allocator, exhausted) = HeapAllocator::new(VIEW_HEAP_BYTES);
    let rt = Runtime::new_with_alloc(allocator).map_err(|_| vm_err("UI VM runtime init failed"))?;
    rt.set_max_stack_size(VIEW_STACK_BYTES);
    let denied_import = Rc::new(RefCell::new(None));
    rt.set_loader(
        DenyLoader(Rc::clone(&denied_import)),
        DenyLoader(Rc::clone(&denied_import)),
    );

    let deadline = Rc::new(Cell::new(Duration::MAX));
    let fatal = Arc::new(AtomicBool::new(false));
    rt.set_interrupt_handler(Some(Box::new({
        let stop = Arc::clone(stop);
        let deadline = Rc::clone(&deadline);
        let fatal = Arc::clone(&fatal);
        let exhausted = Arc::clone(&exhausted);
        move || {
            let hit = stop.load(Ordering::Acquire)
                || exhausted.load(Ordering::Acquire)
                || charged_now() >= deadline.get();
            if hit {
                fatal.store(true, Ordering::Release);
            }
            hit
        }
    })));

    let context = Context::full(&rt).map_err(|_| vm_err("UI VM context init failed"))?;
    let outcome = context.with(|ctx| -> Result<()> {
        install_globals(&ctx).map_err(|_| vm_err("UI VM globals install failed"))?;
        let timers = Timers::new();
        timers
            .install(&ctx)
            .map_err(|_| vm_err("UI VM timers install failed"))?;
        let state = install_bridge_globals(&ctx, params_json, vm_sender, callbacks)
            .map_err(|err| extract_ctx_error(&ctx, &err, "UI VM bridge install failed"))?;

        let run_result = (|| -> Result<()> {
            deadline.set(charged_now().saturating_add(VIEW_LOAD_BUDGET));
            let load_started = Instant::now();
            let promise = Module::evaluate(ctx.clone(), "ui/bundle.js", code).map_err(|err| {
                if let Some(specifier) = denied_import.borrow().as_deref() {
                    return vm_err(&format!(
                        "denied: unsupported UI module import '{specifier}'"
                    ));
                }
                extract_ctx_error(&ctx, &err, "plugin UI evaluation failed")
            })?;
            let mut ready = false;

            loop {
                if !ready {
                    check_limits(stop, &fatal, &exhausted)?;
                    deadline.set(charged_now().saturating_add(VIEW_LOAD_BUDGET));
                    if poll_loading(&ctx, &promise, load_started, stop, &fatal, &exhausted)? {
                        ready = true;
                        (callbacks.on_ready)();
                    }
                }
                check_limits(stop, &fatal, &exhausted)?;
                deadline.set(Duration::MAX);

                if ready {
                    match receiver.recv_timeout(timers.wait()) {
                        Ok(inbound) => {
                            if handle_inbound(
                                &ctx, &state, inbound, &deadline, stop, &fatal, &exhausted,
                            )? {
                                return Ok(());
                            }
                        }
                        Err(std_mpsc::RecvTimeoutError::Timeout) => {}
                        Err(std_mpsc::RecvTimeoutError::Disconnected) => return Ok(()),
                    }
                } else {
                    while let Ok(inbound) = receiver.try_recv() {
                        if handle_inbound(
                            &ctx, &state, inbound, &deadline, stop, &fatal, &exhausted,
                        )? {
                            return Ok(());
                        }
                    }
                    std::thread::sleep(timers.wait());
                }

                deadline.set(charged_now().saturating_add(VIEW_CALL_BUDGET));
                drain_jobs(&ctx, stop, &fatal, &exhausted)?;
                timers
                    .run()
                    .map_err(|err| extract_ctx_error(&ctx, &err, "plugin UI timer failed"))?;
                drain_jobs(&ctx, stop, &fatal, &exhausted)?;
            }
        })();

        state.waiting.borrow_mut().clear();
        state.listeners.borrow_mut().clear();
        timers.clear();
        let _ = ctx.globals().remove("__byokViewHost");
        run_result
    });
    rt.set_interrupt_handler(None);
    drop(context);
    rt.run_gc();
    outcome
}

fn install_bridge_globals<'js>(
    ctx: &Ctx<'js>,
    params_json: &str,
    vm_sender: &std_mpsc::Sender<VmInbound>,
    callbacks: &VmCallbacks,
) -> rquickjs::Result<Rc<ViewVmState<'js>>> {
    let parse_json: Function<'js> = ctx.eval("s => JSON.parse(s)")?;
    let params_val: Value<'js> = parse_json.call((params_json,))?;

    let state = Rc::new(ViewVmState {
        waiting: RefCell::new(HashMap::new()),
        next_call_id: Cell::new(0),
        listeners: Rc::new(RefCell::new(BTreeMap::new())),
        next_listener_id: Rc::new(Cell::new(1)),
    });

    let bridge_obj = rquickjs::Object::new(ctx.clone())?;
    bridge_obj.set("params", params_val)?;

    let send_ui_cb = Arc::clone(&callbacks.send_ui);
    let send_ui = Function::new(ctx.clone(), move |frame_json: String| {
        (send_ui_cb)(frame_json);
    })?;
    bridge_obj.set("sendUi", send_ui)?;

    let call_host_state = Rc::clone(&state);
    let call_host_cb = Arc::clone(&callbacks.call_host);
    let call_sender = vm_sender.clone();
    let call_host = Function::new(
        ctx.clone(),
        move |ctx: Ctx<'js>,
              method: String,
              payload_json: String|
              -> rquickjs::Result<Promise<'js>> {
            let (promise, resolve, reject) = ctx.promise()?;
            let id = call_host_state.next_call_id.get().wrapping_add(1);
            call_host_state.next_call_id.set(id);
            call_host_state
                .waiting
                .borrow_mut()
                .insert(id, PendingHostCall { resolve, reject });
            (call_host_cb)(id, method, payload_json, call_sender.clone());
            Ok(promise)
        },
    )?;
    bridge_obj.set("callHost", call_host)?;

    let listeners = Rc::clone(&state.listeners);
    let next_listener_id = Rc::clone(&state.next_listener_id);
    let on_host_message = Function::new(
        ctx.clone(),
        move |ctx: Ctx<'js>, listener: Function<'js>| -> rquickjs::Result<Function<'js>> {
            let id = next_listener_id.get();
            next_listener_id.set(id.wrapping_add(1));
            listeners.borrow_mut().insert(id, listener);
            let remove_map = Rc::clone(&listeners);
            Function::new(ctx, move || {
                remove_map.borrow_mut().remove(&id);
            })
        },
    )?;
    bridge_obj.set("onHostMessage", on_host_message)?;

    ctx.globals().set("__byokViewHost", bridge_obj)?;
    Ok(state)
}

fn handle_inbound<'js>(
    ctx: &Ctx<'js>,
    state: &ViewVmState<'js>,
    inbound: VmInbound,
    deadline: &Cell<Duration>,
    stop: &AtomicBool,
    fatal: &AtomicBool,
    exhausted: &AtomicBool,
) -> Result<bool> {
    match inbound {
        VmInbound::Frame(frame_json) => {
            deadline.set(charged_now().saturating_add(VIEW_CALL_BUDGET));
            deliver_to_listeners(ctx, state, &frame_json, stop, fatal, exhausted)?;
            Ok(false)
        }
        VmInbound::CallReply { id, result } => {
            deadline.set(charged_now().saturating_add(VIEW_CALL_BUDGET));
            if let Some(pending) = state.waiting.borrow_mut().remove(&id) {
                match result {
                    Ok(payload_json) => {
                        pending
                            .resolve
                            .call::<_, ()>((payload_json,))
                            .map_err(|err| {
                                extract_ctx_error(ctx, &err, "resolve callHost failed")
                            })?;
                    }
                    Err(message) => {
                        let error_ctor: Function<'js> =
                            ctx.eval("m => new Error(m)").map_err(|err| {
                                extract_ctx_error(ctx, &err, "error ctor eval failed")
                            })?;
                        let js_err: Value<'js> = error_ctor.call((message,)).map_err(|err| {
                            extract_ctx_error(ctx, &err, "error construct failed")
                        })?;
                        pending.reject.call::<_, ()>((js_err,)).map_err(|err| {
                            extract_ctx_error(ctx, &err, "reject callHost failed")
                        })?;
                    }
                }
            }
            drain_jobs(ctx, stop, fatal, exhausted)?;
            Ok(false)
        }
        VmInbound::Close { view_id } => {
            deadline.set(charged_now().saturating_add(CLOSE_BUDGET));
            let closed_frame = serde_json::json!({
                "type": "ui.closed",
                "viewId": view_id,
            })
            .to_string();
            let _ = deliver_to_listeners(ctx, state, &closed_frame, stop, fatal, exhausted);
            Ok(true)
        }
    }
}

fn deliver_to_listeners<'js>(
    ctx: &Ctx<'js>,
    state: &ViewVmState<'js>,
    frame_json: &str,
    stop: &AtomicBool,
    fatal: &AtomicBool,
    exhausted: &AtomicBool,
) -> Result<()> {
    let fns: Vec<Function<'js>> = state.listeners.borrow().values().cloned().collect();
    for listener in fns {
        check_limits(stop, fatal, exhausted)?;
        listener
            .call::<_, ()>((frame_json,))
            .map_err(|err| extract_ctx_error(ctx, &err, "plugin UI message listener failed"))?;
    }
    drain_jobs(ctx, stop, fatal, exhausted)
}

fn poll_loading(
    ctx: &Ctx<'_>,
    promise: &Promise<'_>,
    started: Instant,
    stop: &AtomicBool,
    fatal: &AtomicBool,
    exhausted: &AtomicBool,
) -> Result<bool> {
    if started.elapsed() > VIEW_LOAD_BUDGET && promise.state() == PromiseState::Pending {
        return Err(vm_err("plugin UI module loading timed out"));
    }
    drain_jobs(ctx, stop, fatal, exhausted)?;
    match promise.state() {
        PromiseState::Rejected => {
            let _ = promise.result::<Value<'_>>();
            let _ = ctx.catch();
            Err(vm_err("plugin UI module evaluation rejected"))
        }
        PromiseState::Resolved => Ok(true),
        PromiseState::Pending => Ok(false),
    }
}

fn check_limits(stop: &AtomicBool, fatal: &AtomicBool, exhausted: &AtomicBool) -> Result<()> {
    if stop.load(Ordering::Acquire) {
        return Err(Error::Cancelled);
    }
    if exhausted.load(Ordering::Acquire) {
        return Err(vm_err("plugin UI memory limit exceeded"));
    }
    if fatal.load(Ordering::Acquire) {
        return Err(vm_err("plugin UI CPU time budget exceeded"));
    }
    Ok(())
}

fn drain_jobs(
    ctx: &Ctx<'_>,
    stop: &AtomicBool,
    fatal: &AtomicBool,
    exhausted: &AtomicBool,
) -> Result<()> {
    while ctx.execute_pending_job() {
        check_limits(stop, fatal, exhausted)?;
    }
    check_limits(stop, fatal, exhausted)
}

fn extract_ctx_error(ctx: &Ctx<'_>, error: &rquickjs::Error, fallback: &str) -> Error {
    let caught = ctx.catch();
    if let Some(obj) = caught.as_object()
        && let Ok(msg) = obj.get::<_, String>("message")
        && !msg.is_empty()
    {
        return vm_err(&msg);
    }
    let detail = error.to_string();
    if detail.is_empty() {
        vm_err(fallback)
    } else {
        vm_err(&detail)
    }
}

fn vm_err(message: &str) -> Error {
    Error::Runtime(message.to_owned())
}
