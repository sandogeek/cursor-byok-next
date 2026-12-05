//! Shared `QuickJS` engine primitives for the plugin worker VM and the UI VM.
//! Owns heap/stack ceilings, thread-CPU interrupt, module-load polling, job
//! drain, and join-on-drop so the two runtimes do not drift.

use rquickjs::{Ctx, Promise, Runtime, promise::PromiseState};
use std::{
    cell::Cell,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};

use super::{Error, Result};

/// Independent plugin/UI heap: not the host UI allocator.
pub(in crate::plugins) const HEAP_BYTES: usize = 64 * 1024 * 1024;
pub(in crate::plugins) const STACK_BYTES: usize = 512 * 1024;

/// Interrupt flags and the current JS CPU deadline for one VM thread.
pub(in crate::plugins) struct Interrupt {
    stop: Arc<AtomicBool>,
    fatal: Arc<AtomicBool>,
    exhausted: Arc<AtomicBool>,
    deadline: Rc<Cell<Duration>>,
}

impl Interrupt {
    pub(in crate::plugins) fn new(stop: Arc<AtomicBool>, exhausted: Arc<AtomicBool>) -> Self {
        Self {
            stop,
            fatal: Arc::new(AtomicBool::new(false)),
            exhausted,
            deadline: Rc::new(Cell::new(Duration::MAX)),
        }
    }

    pub(in crate::plugins) fn clone_fatal(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.fatal)
    }

    pub(in crate::plugins) fn clone_exhausted(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.exhausted)
    }

    pub(in crate::plugins) fn limits(&self, kind: LimitKind) -> EngineLimits<'_> {
        EngineLimits {
            interrupt: self,
            kind,
        }
    }

    pub(in crate::plugins) fn install(&self, rt: &Runtime) {
        rt.set_interrupt_handler(Some(Box::new({
            let stop = Arc::clone(&self.stop);
            let deadline = Rc::clone(&self.deadline);
            let fatal = Arc::clone(&self.fatal);
            let exhausted = Arc::clone(&self.exhausted);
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
    }

    pub(in crate::plugins) fn set_budget(&self, budget: Duration) {
        self.deadline.set(charged_now().saturating_add(budget));
    }

    pub(in crate::plugins) fn clear_budget(&self) {
        self.deadline.set(Duration::MAX);
    }
}

/// Which VM is charging a shared interrupt: error wording differs, the flags do not.
#[derive(Clone, Copy)]
pub(in crate::plugins) enum LimitKind {
    Plugin,
    Ui,
}

/// Borrowed view of interrupt flags used on the VM thread's event loop.
pub(in crate::plugins) struct EngineLimits<'a> {
    interrupt: &'a Interrupt,
    kind: LimitKind,
}

impl EngineLimits<'_> {
    pub(in crate::plugins) fn check(&self) -> Result<()> {
        match self.kind {
            LimitKind::Plugin => {
                if self.interrupt.stop.load(Ordering::Acquire)
                    || self.interrupt.fatal.load(Ordering::Acquire)
                    || self.interrupt.exhausted.load(Ordering::Acquire)
                {
                    return Err(Error::Runtime("plugin VM resource limit or stop".into()));
                }
            }
            LimitKind::Ui => {
                if self.interrupt.stop.load(Ordering::Acquire) {
                    return Err(Error::Cancelled);
                }
                if self.interrupt.exhausted.load(Ordering::Acquire) {
                    return Err(Error::Runtime("plugin UI memory limit exceeded".into()));
                }
                if self.interrupt.fatal.load(Ordering::Acquire) {
                    return Err(Error::Runtime("plugin UI CPU time budget exceeded".into()));
                }
            }
        }
        Ok(())
    }

    pub(in crate::plugins) fn drain_jobs(&self, ctx: &Ctx<'_>) -> Result<()> {
        while ctx.execute_pending_job() {
            self.check()?;
        }
        self.check()
    }
}

pub(in crate::plugins) fn poll_loading(
    ctx: &Ctx<'_>,
    promise: &Promise<'_>,
    started: Instant,
    timeout: Duration,
    limits: &EngineLimits<'_>,
    timeout_msg: &str,
    rejected_msg: &str,
) -> Result<bool> {
    if started.elapsed() > timeout && promise.state() == PromiseState::Pending {
        return Err(Error::Runtime(timeout_msg.to_owned()));
    }
    limits.drain_jobs(ctx)?;
    match promise.state() {
        PromiseState::Rejected => {
            let _ = promise.result::<rquickjs::Value<'_>>();
            let _ = ctx.catch();
            Err(Error::Runtime(rejected_msg.to_owned()))
        }
        PromiseState::Resolved => Ok(true),
        PromiseState::Pending => Ok(false),
    }
}

/// Joins a VM thread without blocking a Tokio worker when an executor is running.
pub(in crate::plugins) fn join_vm_thread(thread: Option<JoinHandle<()>>) {
    let Some(thread) = thread else {
        return;
    };
    if let Ok(handle) = tokio::runtime::Handle::try_current() {
        handle.spawn_blocking(move || {
            let _ = thread.join();
        });
    } else {
        let _ = thread.join();
    }
}

#[cfg(unix)]
fn charged_now() -> Duration {
    let mut time = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: the VM thread supplies a writable timespec; this clock measures only this thread.
    let result = unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &raw mut time) };
    if result != 0 {
        return Duration::MAX;
    }
    Duration::new(
        u64::try_from(time.tv_sec).unwrap_or_default(),
        u32::try_from(time.tv_nsec).unwrap_or_default(),
    )
}

#[cfg(windows)]
fn charged_now() -> Duration {
    use windows_sys::Win32::{
        Foundation::FILETIME,
        System::Threading::{GetCurrentThread, GetThreadTimes},
    };
    let mut creation = FILETIME::default();
    let mut exit = FILETIME::default();
    let mut kernel = FILETIME::default();
    let mut user = FILETIME::default();
    // SAFETY: `GetCurrentThread` returns a pseudo-handle that is always valid for
    // the calling thread and needs no cleanup.
    let thread = unsafe { GetCurrentThread() };
    // SAFETY: `thread` is the current-thread pseudo-handle; the four `FILETIME`
    // locals are writable for the duration of the call.
    let success = unsafe {
        GetThreadTimes(
            thread,
            &raw mut creation,
            &raw mut exit,
            &raw mut kernel,
            &raw mut user,
        )
    };
    if success == 0 {
        return Duration::MAX;
    }
    let ticks =
        |time: FILETIME| (u64::from(time.dwHighDateTime) << 32) | u64::from(time.dwLowDateTime);
    Duration::from_nanos(
        ticks(kernel)
            .saturating_add(ticks(user))
            .saturating_mul(100),
    )
}
