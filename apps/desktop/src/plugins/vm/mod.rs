//! Thread-confined plugin VMs, independent of NSH's UI runtime.
mod allocator;
mod collect;
mod globals;
mod host_module;
pub(super) mod loader;
mod natives;
pub(super) mod protocol;
mod runtime;
mod timers;
pub(in crate::plugins) use allocator::HeapAllocator;
pub(super) use collect::collect;
pub(in crate::plugins) use globals::install as install_globals;
pub(in crate::plugins) use runtime::charged_now;
pub(super) use runtime::{Session, spawn};
pub(in crate::plugins) use timers::Timers;

#[cfg(test)]
mod tests;
