//! One OS thread and independent bounded `QuickJS` heap per plugin session.
use super::{HeapAllocator, Timers, loader::Modules, natives::Bridge};
use crate::plugins::{
    Error, Result,
    engine::{HEAP_BYTES, Interrupt, LimitKind, STACK_BYTES, join_vm_thread, poll_loading},
    host_calls::HostContext,
    invocation::Pending,
};
use rquickjs::{Context, Function, Module, Runtime};
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc as channel,
    },
    time::{Duration, Instant},
};
use tokio::sync::mpsc;

pub(super) const MAX_FRAME: usize = 16 * 1024 * 1024;
const WRITE_QUEUE_FRAMES: usize = 32;
const EVENT_QUEUE_ITEMS: usize = 4096;
const CPU_BUDGET: Duration = Duration::from_secs(5);
const LOAD_BUDGET: Duration = Duration::from_secs(10);

pub(in crate::plugins) struct Session {
    pub writer: channel::SyncSender<Vec<u8>>,
    pub output: Option<mpsc::Receiver<Vec<u8>>>,
    pub stop: Arc<AtomicBool>,
    pub thread: Option<std::thread::JoinHandle<()>>,
}

impl Session {
    /// Signals this generation to exit. Does not join the VM thread.
    pub(in crate::plugins) fn request_stop(&self) {
        self.stop.store(true, Ordering::Release);
    }

    /// Signals this generation to exit and takes the join handle, if it is
    /// still owned here.
    pub(in crate::plugins) fn take_thread(&mut self) -> Option<std::thread::JoinHandle<()>> {
        self.request_stop();
        self.thread.take()
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.request_stop();
        join_vm_thread(self.thread.take());
    }
}

pub(in crate::plugins) fn spawn(
    modules: Modules,
    entry: String,
    pending: &Arc<Pending>,
    host: HostContext,
) -> Result<Session> {
    let (writer, from_host) = channel::sync_channel(WRITE_QUEUE_FRAMES);
    let (to_host, output) = mpsc::channel(EVENT_QUEUE_ITEMS);
    let stop = Arc::new(AtomicBool::new(false));
    let handle = tokio::runtime::Handle::current();
    let thread_stop = Arc::clone(&stop);
    let thread_pending = Arc::clone(pending);
    let thread = std::thread::Builder::new()
        .name("plugin-vm".into())
        .spawn(move || {
            let result = run(
                &modules,
                &entry,
                "sdk/worker.js",
                &from_host,
                &to_host,
                &thread_stop,
                Some((Arc::clone(&thread_pending), host, handle)),
            );
            if result.is_err() {
                tracing::warn!(target: "plugin", "plugin VM failed; generation discarded");
            }
            thread_pending.close("plugin VM stopped");
            thread_stop.store(true, Ordering::Release);
        })?;
    Ok(Session {
        writer,
        output: Some(output),
        stop,
        thread: Some(thread),
    })
}

pub(super) fn run(
    modules: &Modules,
    entry: &str,
    main: &str,
    input: &channel::Receiver<Vec<u8>>,
    output: &mpsc::Sender<Vec<u8>>,
    stop: &Arc<AtomicBool>,
    capabilities: Option<(Arc<Pending>, HostContext, tokio::runtime::Handle)>,
) -> Result<()> {
    let (allocator, exhausted) = HeapAllocator::new(HEAP_BYTES);
    let rt = Runtime::new_with_alloc(allocator).map_err(vm_error)?;
    rt.set_max_stack_size(STACK_BYTES);
    rt.set_loader(modules.clone(), modules.clone());
    let interrupt = Interrupt::new(Arc::clone(stop), exhausted);
    interrupt.install(&rt);
    let limits = interrupt.limits(LimitKind::Plugin);
    let context = Context::full(&rt).map_err(vm_error)?;
    context.with(|ctx| -> Result<()> {
        install_session(&ctx, entry, output, &interrupt, stop)?;
        super::globals::install(&ctx).map_err(vm_error)?;
        let timers = Timers::new();
        timers.install(&ctx).map_err(vm_error)?;
        let (done_tx, done_rx) = channel::channel();
        let bridge = capabilities.map(|(pending, host, handle)| {
            Rc::new(Bridge {
                host,
                pending,
                handle,
                done: done_tx,
                waiting: RefCell::new(HashMap::new()),
                sequence: Cell::new(0),
            })
        });
        if let Some(bridge) = &bridge {
            bridge.install(&ctx).map_err(vm_error)?;
        }
        let operation = (|| -> Result<()> {
            interrupt.set_budget(CPU_BUDGET);
            let source = modules
                .source(main)
                .ok_or_else(|| Error::Runtime("plugin module unavailable".into()))?;
            let loading_started = Instant::now();
            let promise = Module::evaluate(ctx.clone(), main, source).map_err(vm_error)?;
            let mut ready = false;
            loop {
                limits.check()?;
                if !ready {
                    interrupt.set_budget(CPU_BUDGET);
                    if poll_loading(
                        &ctx,
                        &promise,
                        loading_started,
                        LOAD_BUDGET,
                        &limits,
                        "plugin module loading timed out",
                        "plugin module evaluation rejected",
                    )? {
                        if main == "sdk/collect.js" {
                            return Ok(());
                        }
                        ready = true;
                    }
                }
                interrupt.clear_budget();
                if ready {
                    match input.recv_timeout(timers.wait()) {
                        Ok(frame) => {
                            interrupt.set_budget(CPU_BUDGET);
                            deliver_frame(&ctx, frame)?;
                        }
                        Err(channel::RecvTimeoutError::Timeout) => {}
                        Err(channel::RecvTimeoutError::Disconnected) => return Ok(()),
                    }
                } else {
                    std::thread::sleep(timers.wait());
                }
                interrupt.set_budget(CPU_BUDGET);
                if let Some(bridge) = &bridge {
                    bridge.cancel_finished(&ctx).map_err(vm_error)?;
                    for done in done_rx.try_iter() {
                        bridge.complete(&ctx, done).map_err(vm_error)?;
                    }
                }
                limits.drain_jobs(&ctx)?;
                timers.run().map_err(vm_error)?;
                limits.drain_jobs(&ctx)?;
            }
        })();
        if let Some(bridge) = &bridge {
            bridge.waiting.borrow_mut().clear();
        }
        timers.clear();
        operation
    })
}

fn deliver_frame(ctx: &rquickjs::Ctx<'_>, frame: Vec<u8>) -> Result<()> {
    if frame.len() > MAX_FRAME {
        return Err(Error::Runtime("plugin input exceeded limit".into()));
    }
    let recv: Function<'_> = ctx.globals().get("__recv").map_err(vm_error)?;
    let line =
        String::from_utf8(frame).map_err(|_| Error::Runtime("invalid plugin frame".into()))?;
    recv.call::<_, ()>((line,)).map_err(vm_error)
}

fn install_session(
    ctx: &rquickjs::Ctx<'_>,
    entry: &str,
    output: &mpsc::Sender<Vec<u8>>,
    interrupt: &Interrupt,
    stop: &Arc<AtomicBool>,
) -> Result<()> {
    let entry = entry.to_owned();
    let entry_native = Function::new(ctx.clone(), move || entry.clone()).map_err(vm_error)?;
    ctx.globals()
        .set("__entry", entry_native)
        .map_err(vm_error)?;
    let send_native = Function::new(ctx.clone(), {
        let output = output.clone();
        let fatal = interrupt.clone_fatal();
        let stop = Arc::clone(stop);
        let exhausted = interrupt.clone_exhausted();
        move |frame: String| {
            if fatal.load(Ordering::Acquire)
                || stop.load(Ordering::Acquire)
                || exhausted.load(Ordering::Acquire)
            {
                return;
            }
            if frame.len() > MAX_FRAME || output.try_send(frame.into_bytes()).is_err() {
                fatal.store(true, Ordering::Release);
                tracing::warn!(target: "plugin", "plugin output exceeded session limit");
            }
        }
    })
    .map_err(vm_error)?;
    ctx.globals().set("__send", send_native).map_err(vm_error)?;
    Ok(())
}

fn vm_error(_error: rquickjs::Error) -> Error {
    Error::Runtime("plugin VM evaluation failed".into())
}
