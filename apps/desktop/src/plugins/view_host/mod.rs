//! Embedded NSH child-view host (`plugin-nsh-view`) for Stage 1 prototype
//! verification: isolation, VM limits, `HostChannel` bridge, occlusion
//! fallback, and inline-root mounting so a plugin `mount()` stays inside
//! the host surface instead of opening a desktop window.

pub(crate) mod bridge;
#[cfg(target_os = "linux")]
pub(crate) mod linux;
#[cfg(target_os = "macos")]
pub(crate) mod macos;
#[cfg(target_os = "windows")]
pub(crate) mod windows;

use std::{
    path::PathBuf,
    sync::{
        Arc, OnceLock,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

use nsh_core::{
    JsonValue,
    access::Capabilities,
    platform::{Appearance, Locale},
};
use nsh_engine::{AppError, Bundle, HostChannel, Limits, Policy, Trial};
use serde_json::{Map, json};

use self::bridge::{PluginViewRegistry, ViewSessionGuard};

static LIVE_REGISTRY: OnceLock<Arc<PluginViewRegistry>> = OnceLock::new();

pub(crate) fn install_registry(registry: Arc<PluginViewRegistry>) {
    let _ = LIVE_REGISTRY.set(registry);
}

pub(crate) fn attach_channel(
    channel: &HostChannel,
    params: &Map<String, JsonValue>,
    emit: ViewEventFn,
) -> Option<ViewSessionGuard> {
    let plugin_id = params
        .get("pluginId")
        .and_then(JsonValue::as_str)
        .filter(|value| !value.is_empty());
    let view_id = params
        .get("viewId")
        .and_then(JsonValue::as_str)
        .filter(|value| !value.is_empty());
    if plugin_id.is_none() || view_id.is_none() {
        return None;
    }

    #[cfg(any(test, feature = "plugin-view-prototype"))]
    if view_id == Some("prototype") {
        configure_host_channel(channel, emit);
        return None;
    }

    if let (Some(plugin_id), Some(view_id), Some(registry)) =
        (plugin_id, view_id, LIVE_REGISTRY.get())
        && let Some(guard) = registry.configure_registered_channel(plugin_id, view_id, channel)
    {
        return Some(guard);
    }

    (emit)(
        "error",
        json!({
            "message": "closed: unknown_view",
            "code": "closed",
            "fatal": true,
        }),
    );
    None
}

/// Native component name exposed via `nativeComponent("plugin-nsh-view", ...)`.
pub(crate) const PLUGIN_VIEW_COMPONENT: &str = "plugin-nsh-view";

/// Memory limit for each embedded plugin UI `QuickJS` VM (64 MiB).
const PLUGIN_VIEW_MEMORY_BYTES: usize = 64 << 20;
/// Maximum initial bundle evaluation duration (10 s).
const PLUGIN_VIEW_LOAD_BUDGET: Duration = Duration::from_secs(10);
/// Maximum synchronous JS turn duration (2 s).
const PLUGIN_VIEW_CALL_BUDGET: Duration = Duration::from_secs(2);
/// Maximum UI nodes a plugin view may retain (50,000).
const PLUGIN_VIEW_MAX_NODES: usize = 50_000;
/// Maximum JSON payload size across `HostChannel` (1 MiB).
const MAX_HOST_PAYLOAD_BYTES: usize = 1024 * 1024;

/// Host restore hooks passed from `lib.rs` so `view_host` stays decoupled from
/// the crate root's generated macro entry points.
pub(crate) struct HostHooks<C: 'static> {
    pub(crate) restore_ui_sets: fn(),
    pub(crate) restore_components: fn(),
    pub(crate) _marker: std::marker::PhantomData<fn(C)>,
}

impl<C: 'static> Clone for HostHooks<C> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<C: 'static> Copy for HostHooks<C> {}

impl<C: 'static> std::fmt::Debug for HostHooks<C> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HostHooks").finish_non_exhaustive()
    }
}

/// Fixed VM resource limits enforced on every plugin view.
pub(crate) fn plugin_view_limits() -> Limits {
    Limits {
        memory_bytes: PLUGIN_VIEW_MEMORY_BYTES,
        load_budget: PLUGIN_VIEW_LOAD_BUDGET,
        call_budget: PLUGIN_VIEW_CALL_BUDGET,
        max_nodes: PLUGIN_VIEW_MAX_NODES,
        ..Limits::default()
    }
}

/// Fixed security policy for plugin views: `host: ["plugin.*"]` plus
/// `statusBar` (a desktop no-op that NSH still emits on every commit).
/// Network, fs, clipboard, picker, speech, notifications, process,
/// webview, openUrl, and `application` remain denied — granting
/// `application` would let a child view replace the host menu, tray,
/// shortcuts, or quit handling.
pub(crate) fn plugin_view_policy() -> Policy {
    let declared = Capabilities::from_json(&json!({
        "host": ["plugin.*"],
        "statusBar": true
    }))
    .expect("static plugin view capability declaration must parse");
    Policy {
        harden: true,
        declared: Some(declared.clone()),
        granted: Some(declared),
    }
}

/// Builds a hardened source bundle with `Trial` fatal-error reporting attached.
pub(crate) fn build_plugin_bundle(code: String, trial: Arc<dyn Trial>) -> Bundle {
    let mut bundle = Bundle::source(code).with_policy(plugin_view_policy());
    bundle.trial = Some(trial);
    bundle
}

/// Host `nsh.json` `"theme"` section serialized for `AppView::set_theme_overrides`,
/// so child NSH surfaces share the host's palette and radii in light and dark modes.
pub(crate) fn host_theme_json() -> Option<&'static str> {
    static THEME_JSON: OnceLock<Option<String>> = OnceLock::new();
    THEME_JSON
        .get_or_init(|| {
            let raw: JsonValue = serde_json::from_str(include_str!("../../../nsh.json")).ok()?;
            let theme = raw.get("theme")?;
            serde_json::to_string(theme).ok()
        })
        .as_deref()
}

/// Event emitter callback bridging child-engine notifications to the host TSX node.
pub(crate) type ViewEventFn = Arc<dyn Fn(&str, JsonValue) + Send + Sync>;

/// Fatal-error reporter wired into `Bundle::trial` for a specific load generation.
pub(crate) struct ViewTrial {
    generation: u64,
    current_generation: Arc<AtomicU64>,
    emit: ViewEventFn,
}

impl std::fmt::Debug for ViewTrial {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ViewTrial")
            .field("generation", &self.generation)
            .finish_non_exhaustive()
    }
}

impl ViewTrial {
    pub(crate) fn new(
        generation: u64,
        current_generation: Arc<AtomicU64>,
        emit: ViewEventFn,
    ) -> Arc<Self> {
        Arc::new(Self {
            generation,
            current_generation,
            emit,
        })
    }
}

impl Trial for ViewTrial {
    fn healthy(&self) {
        if self.current_generation.load(Ordering::Relaxed) != self.generation {
            return;
        }
        (self.emit)("ready", json!({ "generation": self.generation }));
    }

    fn failed(&self, error: &AppError) {
        if self.current_generation.load(Ordering::Relaxed) != self.generation {
            return;
        }
        (self.emit)(
            "error",
            json!({
                "message": error.to_string(),
                "fatal": error.is_fatal(),
            }),
        );
    }
}

/// Wires Stage 1 prototype `HostChannel` handlers (`plugin.call`, `plugin.sub`,
/// `plugin.openUrl`) and blocks direct `openUrl`.
#[cfg(any(test, feature = "plugin-view-prototype"))]
pub(crate) fn configure_host_channel(channel: &HostChannel, emit: ViewEventFn) {
    let seq = Arc::new(AtomicU64::new(0));
    let call_seq = Arc::clone(&seq);
    let call_emit = Arc::clone(&emit);
    let params_channel = channel.clone();

    channel.handle("plugin.call", move |call| {
        let data = call.data();
        if payload_exceeds_limit(data) {
            call.reject("payload_too_large: exceeds 1 MiB");
            return;
        }
        let Some(method) = data.get("method").and_then(JsonValue::as_str) else {
            call.reject("invalid_params: missing method");
            return;
        };
        let params = data.get("params").cloned().unwrap_or(JsonValue::Null);
        let next_seq = call_seq.fetch_add(1, Ordering::Relaxed) + 1;
        match method {
            "demo.ping" => {
                let host_params = params_channel.params();
                call.resolve(json!({
                    "ok": true,
                    "seq": next_seq,
                    "result": {
                        "pong": true,
                        "pluginId": host_params.get("pluginId").cloned().unwrap_or(JsonValue::Null),
                        "viewId": host_params.get("viewId").cloned().unwrap_or(JsonValue::Null),
                        "echo": params,
                    }
                }));
            }
            "demo.notify" => {
                let event = json!({
                    "event": "demo.changed",
                    "seq": next_seq,
                    "payload": params,
                });
                let _ = params_channel.send("plugin.event", event.clone());
                call_emit("call", json!({ "method": method, "seq": next_seq }));
                call.resolve(json!({ "ok": true, "seq": next_seq, "result": event }));
            }
            _ => {
                let message = format!("unknown_method: {method}");
                call.reject(message);
            }
        }
    });

    channel.handle("plugin.sub", move |call| {
        if payload_exceeds_limit(call.data()) {
            call.reject("payload_too_large: exceeds 1 MiB");
            return;
        }
        let events = call
            .data()
            .get("events")
            .and_then(JsonValue::as_array)
            .cloned()
            .unwrap_or_default();
        call.resolve(json!({ "ok": true, "events": events }));
    });

    channel.handle("plugin.openUrl", move |call| {
        if payload_exceeds_limit(call.data()) {
            call.reject("payload_too_large: exceeds 1 MiB");
            return;
        }
        let Some(url) = call.data().get("url").and_then(JsonValue::as_str) else {
            call.reject("invalid_params: missing url");
            return;
        };
        if !url.starts_with("https://") && !url.starts_with("http://") {
            call.reject("denied: unsupported URL scheme");
            return;
        }
        emit("openUrl", json!({ "url": url }));
        call.resolve(json!({ "ok": true }));
    });

    channel.handle_open_url(|request| {
        // Consume without forwarding to the system browser (already denied by Policy).
        request.handled();
    });
}

fn payload_exceeds_limit(value: &JsonValue) -> bool {
    serde_json::to_vec(value).is_ok_and(|bytes| bytes.len() > MAX_HOST_PAYLOAD_BYTES)
}

/// Parsed props from TSX `<PluginNshView />`, shared across platform hosts.
#[derive(Debug, Clone, Default)]
pub(crate) struct ParsedViewState {
    code: Option<String>,
    asset_dir: Option<PathBuf>,
    params: Map<String, JsonValue>,
    appearance: Appearance,
    locale: Option<Locale>,
    theme_overrides: Option<String>,
    occluded: bool,
}

impl ParsedViewState {
    pub(crate) fn code(&self) -> Option<&str> {
        self.code.as_deref()
    }

    pub(crate) fn identity(&self) -> Option<(&str, &str)> {
        let plugin_id = self
            .params
            .get("pluginId")
            .and_then(JsonValue::as_str)
            .filter(|value| !value.is_empty())?;
        let view_id = self
            .params
            .get("viewId")
            .and_then(JsonValue::as_str)
            .filter(|value| !value.is_empty())?;
        Some((plugin_id, view_id))
    }

    pub(crate) fn asset_dir(&self) -> Option<&PathBuf> {
        self.asset_dir.as_ref()
    }

    pub(crate) fn locale(&self) -> Option<Locale> {
        self.locale
    }

    pub(crate) fn theme_overrides(&self) -> Option<&str> {
        self.theme_overrides.as_deref()
    }

    pub(crate) fn resolved_theme(&self) -> Option<&str> {
        match &self.theme_overrides {
            Some(overrides) => Some(overrides.as_str()),
            None => host_theme_json(),
        }
    }

    pub(crate) fn is_occluded(&self) -> bool {
        self.occluded
    }

    pub(crate) fn sync_params(&self, channel: &HostChannel) {
        channel.set_params(self.params.clone());
    }

    pub(crate) fn send_env(&self, channel: &HostChannel) {
        let appearance = match self.appearance {
            Appearance::Light => "light",
            Appearance::Dark => "dark",
            Appearance::System => "system",
        };
        let _ = channel.send(
            "plugin.env",
            json!({
                "params": self.params,
                "appearance": appearance,
            }),
        );
    }

    pub(crate) fn attach_channel(
        &self,
        channel: &HostChannel,
        emit: ViewEventFn,
    ) -> Option<ViewSessionGuard> {
        attach_channel(channel, &self.params, emit)
    }

    /// Applies one prop update and reports which platform updates are required.
    pub(crate) fn apply_prop(&mut self, name: &str, value: Option<&JsonValue>) -> PropChange {
        match name {
            "source" => {
                let object = value.and_then(JsonValue::as_object);
                let next_code = object
                    .and_then(|fields| fields.get("code"))
                    .and_then(JsonValue::as_str)
                    .map(str::to_owned);
                let next_asset_dir = object
                    .and_then(|fields| fields.get("assetDir"))
                    .and_then(JsonValue::as_str)
                    .filter(|path| !path.is_empty())
                    .map(PathBuf::from);
                let next_params = object
                    .and_then(|fields| fields.get("params"))
                    .and_then(JsonValue::as_object)
                    .cloned()
                    .unwrap_or_default();
                let code_changed = self.code != next_code;
                let asset_changed = self.asset_dir != next_asset_dir;
                let params_changed = self.params != next_params;
                self.code = next_code;
                self.asset_dir = next_asset_dir;
                self.params = next_params;
                if code_changed {
                    return PropChange::Reload;
                }
                if asset_changed {
                    return PropChange::AssetBase;
                }
                if params_changed {
                    return PropChange::Params;
                }
            }
            "code" => {
                let next = value.and_then(JsonValue::as_str).map(str::to_owned);
                if self.code != next {
                    self.code = next;
                    return PropChange::Reload;
                }
            }
            "assetDir" => {
                let next = value
                    .and_then(JsonValue::as_str)
                    .filter(|s| !s.is_empty())
                    .map(PathBuf::from);
                if self.asset_dir != next {
                    self.asset_dir = next;
                    return PropChange::AssetBase;
                }
            }
            "params" => {
                let next = value
                    .and_then(JsonValue::as_object)
                    .cloned()
                    .unwrap_or_default();
                if self.params != next {
                    self.params = next;
                    return PropChange::Params;
                }
            }
            "appearance" => {
                let next = match value.and_then(JsonValue::as_str) {
                    Some("light") => Appearance::Light,
                    Some("dark") => Appearance::Dark,
                    _ => Appearance::System,
                };
                if self.appearance != next {
                    self.appearance = next;
                    return PropChange::Appearance;
                }
            }
            "locale" => {
                let next = value.and_then(JsonValue::as_str).and_then(Locale::parse);
                if self.locale != next {
                    self.locale = next;
                    return PropChange::Locale;
                }
            }
            "themeOverrides" => {
                let next = value
                    .and_then(JsonValue::as_str)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned);
                if self.theme_overrides != next {
                    self.theme_overrides = next;
                    return PropChange::Theme;
                }
            }
            "occluded" => {
                let next = value.and_then(JsonValue::as_bool).unwrap_or(false);
                if self.occluded != next {
                    self.occluded = next;
                    return PropChange::Occluded;
                }
            }
            _ => {}
        }
        PropChange::None
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PropChange {
    None,
    Reload,
    AssetBase,
    Params,
    Appearance,
    Locale,
    Theme,
    Occluded,
}

#[cfg(test)]
mod tests {
    use super::*;
    use nsh_core::{
        ApproxTextEngine, Command, MountBatch, MountItem,
        desktop::DesktopCommand,
        element::EngineContext,
        platform::{Idiom, Os},
    };
    use nsh_engine::{Engine, EngineConfig, MountSink};
    use std::sync::{
        Mutex,
        mpsc::{self, RecvTimeoutError},
    };

    #[derive(Default)]
    struct TestSink {
        errors: Mutex<Vec<String>>,
    }

    impl MountSink for TestSink {
        fn submit(&self, _batch: MountBatch) {}

        fn report_error(&self, message: &str) {
            self.errors.lock().expect("lock").push(message.to_owned());
        }
    }

    fn run_isolated_bundle(
        code: &str,
    ) -> (Engine, HostChannel, mpsc::Receiver<(String, JsonValue)>) {
        let (tx, rx) = mpsc::channel();
        let emit: ViewEventFn = Arc::new(move |name, data| {
            let _ = tx.send((name.to_owned(), data));
        });
        let channel = HostChannel::new();
        let mut params = Map::new();
        params.insert("pluginId".into(), JsonValue::from("dev.example.test"));
        params.insert("viewId".into(), JsonValue::from("main"));
        channel.set_params(params);
        configure_host_channel(&channel, Arc::clone(&emit));

        let generation = Arc::new(AtomicU64::new(1));
        let trial = ViewTrial::new(1, generation, emit);
        let bundle = build_plugin_bundle(code.to_owned(), trial);
        let mut config = EngineConfig::new(bundle);
        config.limits = plugin_view_limits();
        config.ui_sets = vec![nsh_base::registry()];
        config.host = channel.clone();
        config.environment.os = Os::MacOs;
        let engine = Engine::start(config, || ApproxTextEngine, TestSink::default())
            .expect("isolated child engine starts");
        (engine, channel, rx)
    }

    struct WindowCountSink {
        opens: Arc<Mutex<usize>>,
        ready: mpsc::Sender<()>,
    }

    impl MountSink for WindowCountSink {
        fn submit(&self, batch: MountBatch) {
            let added = batch
                .items
                .iter()
                .filter(|item| {
                    matches!(
                        item,
                        MountItem::Command {
                            command: Command::Desktop(command),
                            ..
                        } if matches!(**command, DesktopCommand::OpenWindow(_))
                    )
                })
                .count();
            if added > 0 {
                *self.opens.lock().expect("lock") += added;
            }
            if !batch.items.is_empty() {
                let _ = self.ready.send(());
            }
        }

        fn report_error(&self, _message: &str) {}
    }

    fn open_windows_for_plain_mount(context: Option<EngineContext>) -> usize {
        let (tx, rx) = mpsc::channel();
        let opens = Arc::new(Mutex::new(0_usize));
        let sink = WindowCountSink {
            opens: Arc::clone(&opens),
            ready: tx,
        };
        let generation = Arc::new(AtomicU64::new(1));
        let emit: ViewEventFn = Arc::new(|_, _| {});
        let trial = ViewTrial::new(1, generation, emit);
        let bundle = build_plugin_bundle(
            r#"
            import { mount } from "nsh";
            import { element } from "nsh:rt";
            mount(() => element("view"));
            "#
            .into(),
            trial,
        );
        let mut config = EngineConfig::new(bundle);
        config.limits = plugin_view_limits();
        config.ui_sets = vec![nsh_base::registry()];
        config.environment.os = Os::MacOs;
        config.environment.idiom = Idiom::Desktop;
        if let Some(context) = context {
            config.context = context;
        }
        let _engine =
            Engine::start(config, || ApproxTextEngine, sink).expect("desktop child engine starts");
        rx.recv_timeout(Duration::from_secs(3))
            .expect("first commit arrives");
        let deadline = std::time::Instant::now() + Duration::from_millis(500);
        loop {
            let count = *opens.lock().expect("lock");
            if count > 0 {
                return count;
            }
            let remaining = deadline.saturating_duration_since(std::time::Instant::now());
            if remaining.is_zero() {
                return count;
            }
            let _ = rx.recv_timeout(remaining.min(Duration::from_millis(50)));
        }
    }

    #[test]
    fn desktop_plain_mount_opens_an_implicit_window_without_inline_root() {
        assert_eq!(open_windows_for_plain_mount(None), 1);
    }

    #[test]
    fn plugin_inline_root_keeps_plain_mount_inside_the_host_surface() {
        assert_eq!(
            open_windows_for_plain_mount(Some(nsh_engine::with_inline_root(
                EngineContext::default()
            ))),
            0
        );
    }

    #[test]
    fn attach_channel_waits_for_identity_before_reporting_unknown_view() {
        let (tx, rx) = mpsc::channel();
        let emit: ViewEventFn = Arc::new(move |name, data| {
            let _ = tx.send((name.to_owned(), data));
        });
        let channel = HostChannel::new();
        assert!(attach_channel(&channel, &Map::new(), Arc::clone(&emit)).is_none());
        assert_eq!(rx.try_recv(), Err(mpsc::TryRecvError::Empty));

        let mut params = Map::new();
        params.insert("pluginId".into(), JsonValue::from("dev.example.test"));
        params.insert("viewId".into(), JsonValue::from("overview"));
        assert!(attach_channel(&channel, &params, emit).is_none());
        let (event, payload) = rx
            .recv_timeout(Duration::from_secs(1))
            .expect("unknown view reports after identity is present");
        assert_eq!(event, "error");
        assert_eq!(payload["code"], "closed");
        assert_eq!(payload["message"], "closed: unknown_view");
    }

    #[test]
    fn policy_denies_network_fs_clipboard_open_url_and_allows_plugin_host() {
        let policy = plugin_view_policy();
        let access = policy.access();
        assert!(!access.allows_http("GET", "https://example.com"));
        assert!(!access.allows_open_url("https://example.com"));
        assert!(!access.allows_clipboard());
        assert!(!access.allows_webview("https://example.com"));
        assert!(!access.allows_media("https://example.com/a.png"));
        assert!(access.allows_host("plugin.call"));
        assert!(access.allows_host("plugin.sub"));
        assert!(access.allows_host("plugin.openUrl"));
        assert!(!access.allows_host("cursor.status"));
        assert!(!access.allows_host("other.call"));
        assert!(access.allows_status_bar());
        assert!(!access.allows_application());
    }

    #[test]
    fn source_prop_applies_code_params_and_assets_as_one_reload() {
        let mut state = ParsedViewState::default();
        let source = json!({
            "code": "mount(() => null);",
            "assetDir": "/tmp/plugin-assets",
            "params": { "pluginId": "dev.example.test", "viewId": "main" },
        });
        assert_eq!(
            state.apply_prop("source", Some(&source)),
            PropChange::Reload
        );
        assert_eq!(state.code(), Some("mount(() => null);"));
        assert_eq!(state.identity(), Some(("dev.example.test", "main")));
        assert_eq!(
            state.asset_dir(),
            Some(&PathBuf::from("/tmp/plugin-assets"))
        );
        assert_eq!(state.apply_prop("source", Some(&source)), PropChange::None);
    }

    #[test]
    fn limits_match_specification() {
        let limits = plugin_view_limits();
        assert_eq!(limits.memory_bytes, 64 << 20);
        assert_eq!(limits.load_budget, Duration::from_secs(10));
        assert_eq!(limits.call_budget, Duration::from_secs(2));
        assert_eq!(limits.max_nodes, 50_000);
    }

    #[test]
    fn isolated_vm_blocks_host_native_import_and_native_module() {
        let (_engine, _channel, rx) = run_isolated_bundle(
            r#"import { Harness } from "cursor-byok-next/native"; new Harness();"#,
        );
        let (event, payload) = rx
            .recv_timeout(Duration::from_secs(3))
            .expect("import of host native module must fail");
        assert_eq!(event, "error");
        assert_eq!(payload["fatal"], true);

        let (_engine2, _channel2, rx2) = run_isolated_bundle(
            r#"
            import { host, nativeModule } from "nsh";
            let blocked = false;
            try {
              nativeModule("cursor-byok-next/native");
            } catch (e) {
              blocked = true;
            }
            if (!blocked) throw new Error("nativeModule unexpectedly succeeded");
            void host.call("plugin.call", { method: "demo.notify", params: { blocked } });
            "#,
        );
        let (event, payload) = rx2
            .recv_timeout(Duration::from_secs(3))
            .expect("nativeModule must be rejected");
        assert_eq!(event, "call", "unexpected event payload: {payload:?}");
        assert_eq!(payload["method"], "demo.notify");
    }

    #[test]
    fn isolated_vm_blocks_async_native_module_and_dynamic_import() {
        let (_engine, _channel, rx) = run_isolated_bundle(
            r#"
            import { host, nativeModule } from "nsh";
            setTimeout(async () => {
              let nativeModuleBlocked = false;
              try {
                nativeModule("cursor-byok-next/native");
              } catch (e) {
                nativeModuleBlocked = true;
              }
              let importBlocked = false;
              try {
                await import("cursor-byok-next/native");
              } catch (e) {
                importBlocked = true;
              }
              if (!nativeModuleBlocked || !importBlocked) {
                throw new Error("host native module leaked after load");
              }
              void host.call("plugin.call", {
                method: "demo.notify",
                params: { nativeModuleBlocked, importBlocked },
              });
            }, 0);
            "#,
        );
        let (event, payload) = rx
            .recv_timeout(Duration::from_secs(3))
            .expect("async nativeModule and dynamic import must be rejected");
        assert_eq!(event, "call", "unexpected event payload: {payload:?}");
        assert_eq!(payload["method"], "demo.notify");
    }

    #[test]
    fn isolated_vm_denies_fetch_and_open_url_and_allows_plugin_call() {
        let (_engine, _channel, rx) = run_isolated_bundle(
            r#"
            import { host, openUrl } from "nsh";
            (async () => {
              let fetchDenied = false;
              try {
                await fetch("https://example.com");
              } catch (e) {
                fetchDenied = e.code === "ERR_ACCESS_DENIED";
              }
              let openUrlDenied = false;
              try {
                await openUrl("https://example.com");
              } catch (e) {
                openUrlDenied = e.code === "ERR_ACCESS_DENIED";
              }
              let otherHostDenied = false;
              try {
                await host.call("cursor.status", {});
              } catch (e) {
                otherHostDenied = e.code === "ERR_ACCESS_DENIED";
              }
              const ping = await host.call("plugin.call", { method: "demo.ping", params: { x: 1 } });
              if (!fetchDenied || !openUrlDenied || !otherHostDenied || !ping.result.pong) {
                throw new Error(JSON.stringify({ fetchDenied, openUrlDenied, otherHostDenied, ping }));
              }
              await host.call("plugin.call", {
                method: "demo.notify",
                params: { fetchDenied, openUrlDenied, otherHostDenied },
              });
            })();
            "#,
        );
        let (event, payload) = rx
            .recv_timeout(Duration::from_secs(3))
            .expect("host.call notification expected");
        assert_eq!(event, "call");
        assert_eq!(payload["method"], "demo.notify");
        assert_eq!(payload["seq"], 2);
    }

    #[test]
    fn infinite_loop_hits_call_budget_and_triggers_trial_failure() {
        let (_engine, _channel, rx) = run_isolated_bundle(
            r"
            while (true) {}
            ",
        );
        match rx.recv_timeout(Duration::from_secs(15)) {
            Ok((event, payload)) => {
                assert_eq!(event, "error");
                assert_eq!(payload["fatal"], true);
            }
            Err(RecvTimeoutError::Timeout) => panic!("expected load_budget failure"),
            Err(RecvTimeoutError::Disconnected) => panic!("channel disconnected"),
        }
    }

    #[test]
    fn oom_hits_memory_limit_and_triggers_trial_failure() {
        let (_engine, _channel, rx) = run_isolated_bundle(
            r"
            const chunks = [];
            while (true) {
              chunks.push(new Uint8Array(4 * 1024 * 1024));
            }
            ",
        );
        let (event, payload) = rx
            .recv_timeout(Duration::from_secs(5))
            .expect("OOM must trigger fatal trial failure");
        assert_eq!(event, "error");
        assert_eq!(payload["fatal"], true);
    }
}
