# Vendored NSH desktop hosts (0.7.2)

`nsh-platform-{macos,linux,windows}` 0.7.2's `AppView::load` always starts a
plain JS `mount()` as an implicit desktop window (`OpenWindow`). GPUI already
has `AppOptions::inline_root` for embedding; these three crates do not.

This tree is crates.io 0.7.2 plus that one option:

- `AppOptions::{context, inline_root}`
- `AppView::new` / `make` applies `nsh_engine::with_inline_root` when set
- `AppView::load` forwards `options.context` into `EngineConfig`
- `run_app` clears `inline_root` so standalone hosts stay unchanged

Remove this vendor once upstream ships `inline_root` on the desktop hosts.

Wire-up:

- repo-root `Cargo.toml` `[patch.crates-io]` for `cargo test` / `clippy`
- `apps/desktop/.cargo/config.toml` `[paths]` for `nsh run` / `nsh package`

The macOS crate keeps its original `[[test]]` entries so Cargo `[paths]`
does not change the dependency graph. Those files are empty `#![cfg(any())]`
stubs, not upstream's native tests.
