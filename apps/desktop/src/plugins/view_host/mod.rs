//! Declarative UI host runtime: runs plugin UI bundles inside isolated `QuickJS`
//! VMs, validates `ui.render` / `ui.patch` frames, enforces `plugin.*` bridge
//! permissions, and delivers events/env updates to active view sessions.

pub(crate) mod bridge;
pub(crate) mod protocol;
pub(crate) mod vm;

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};
    use std::{
        collections::{HashMap, VecDeque},
        sync::{
            Arc, OnceLock,
            atomic::{AtomicBool, AtomicU64, Ordering},
            mpsc as std_mpsc,
        },
    };

    use parking_lot::Mutex;
    use serde_json::{Value as JsonValue, json};
    use tokio::sync::Notify;

    use super::{
        bridge::{MAX_BRIDGE_PAYLOAD_BYTES, MAX_OUTBOUND_QUEUE_BYTES, PluginViewRegistry},
        vm::{
            CLOSE_BUDGET, VIEW_CALL_BUDGET, VIEW_HEAP_BYTES, VIEW_LOAD_BUDGET, VIEW_STACK_BYTES,
            VmCallbacks, VmInbound, spawn_ui_vm,
        },
    };
    use crate::plugins::{Error, manifest::PluginManifest};

    /// How long a test waits for a UI VM frame or readiness before declaring it
    /// hung: one full [`VIEW_LOAD_BUDGET`] plus slack for a loaded CI runner.
    const FRAME_TIMEOUT: Duration = Duration::from_secs(VIEW_LOAD_BUDGET.as_secs() + 10);

    fn test_manifest(methods: &JsonValue, network: &[&str]) -> Arc<PluginManifest> {
        Arc::new(
            serde_json::from_value(json!({
                "apiVersion": 1,
                "id": "dev.example.bridge",
                "name": "Bridge",
                "version": "1.0.0",
                "icon": "assets/icon.svg",
                "entry": "main.js",
                "ui": {
                    "entry": "ui/bundle.js",
                    "views": [{ "id": "main", "displayName": "Main" }]
                },
                "methods": methods,
                "permissions": {
                    "network": network,
                    "resourceOrigin": false
                }
            }))
            .expect("manifest should parse"),
        )
    }

    /// Frames a previous [`poll_until`] pulled from the VM but did not consume,
    /// keyed by session so parallel tests never share a backlog. A single
    /// `poll_session` can return several frames at once (for example a
    /// `ui.patch` that triggers a resync and the `ui.render` it answers), and a
    /// linear poll would drop the later ones → the next call blocks forever.
    fn poll_backlog() -> &'static Mutex<HashMap<String, VecDeque<JsonValue>>> {
        static BACKLOG: OnceLock<Mutex<HashMap<String, VecDeque<JsonValue>>>> = OnceLock::new();
        BACKLOG.get_or_init(|| Mutex::new(HashMap::new()))
    }

    async fn poll_until<F>(
        registry: &PluginViewRegistry,
        session_id: &str,
        mut predicate: F,
    ) -> JsonValue
    where
        F: FnMut(&JsonValue) -> bool,
    {
        tokio::time::timeout(FRAME_TIMEOUT, async {
            loop {
                if let Some(frame) = poll_backlog()
                    .lock()
                    .get_mut(session_id)
                    .and_then(VecDeque::pop_front)
                {
                    if predicate(&frame) {
                        return frame;
                    }
                    continue;
                }
                let frames = registry.poll_session(session_id).await;
                assert!(
                    !frames.is_empty(),
                    "view session closed before expected frame arrived"
                );
                let parsed: Vec<JsonValue> = frames
                    .iter()
                    .map(|raw| serde_json::from_str(raw).expect("valid frame JSON"))
                    .collect();
                let mut backlog = poll_backlog().lock();
                let queue = backlog.entry(session_id.to_owned()).or_default();
                queue.extend(parsed);
            }
        })
        .await
        .expect("timed out waiting for expected UI VM frame")
    }

    #[test]
    fn ui_vm_resource_limits_match_contract() {
        assert_eq!(VIEW_HEAP_BYTES, 64 << 20);
        assert_eq!(VIEW_STACK_BYTES, 512 * 1024);
        assert_eq!(VIEW_LOAD_BUDGET, Duration::from_secs(10));
        assert_eq!(VIEW_CALL_BUDGET, Duration::from_secs(2));
    }

    #[tokio::test]
    async fn call_validation_runs_five_step_checks_in_order() {
        let invoked = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let invoked_flag = Arc::clone(&invoked);
        let registry = Arc::new(PluginViewRegistry::with_runner(Arc::new(
            move |_plugin, _method, params, _cancel| {
                invoked_flag.store(true, Ordering::SeqCst);
                Box::pin(async move { Ok(json!({ "echo": params })) })
            },
        )));
        let manifest = test_manifest(
            &json!([
                {
                    "id": "echo",
                    "params": { "count": { "type": "number", "required": true } }
                },
                {
                    "id": "unlisted.net",
                    "network": ["evil.example.com"]
                }
            ]),
            &["api.example.com"],
        );

        let guard = registry
            .open_session_guard(
                Arc::clone(&manifest),
                "main",
                r#"
                const bridge = globalThis.__byokViewHost;
                async function run() {
                  const out = [];
                  for (const call of [
                    { method: "missing" },
                    { method: "echo", params: {} },
                    { method: "echo", params: { count: 1, extra: true } },
                    { method: "unlisted.net", params: {} },
                    { method: "echo", params: { count: 42 } },
                  ]) {
                    try {
                      out.push({ ok: true, data: JSON.parse(await bridge.callHost("plugin.call", JSON.stringify(call))) });
                    } catch (e) {
                      out.push({ ok: false, err: String(e?.message ?? e) });
                    }
                  }
                  bridge.sendUi(JSON.stringify({
                    type: "ui.render",
                    version: 1,
                    viewId: "main",
                    rev: 1,
                    tree: { type: "Text", children: [JSON.stringify({ params: bridge.params, out })] }
                  }));
                }
                void run();
                "#
                .into(),
            )
            .unwrap();

        let frame = poll_until(&registry, guard.session_id(), |v| v["type"] == "ui.render").await;
        let report: JsonValue =
            serde_json::from_str(frame["tree"]["children"][0].as_str().unwrap()).unwrap();
        assert_eq!(report["params"]["pluginId"], "dev.example.bridge");
        assert_eq!(report["params"]["viewId"], "main");
        assert!(
            report["params"]["instanceId"]
                .as_str()
                .is_some_and(|s| !s.is_empty())
        );
        assert!(
            report["out"][0]["err"]
                .as_str()
                .unwrap()
                .contains("unknown_method")
        );
        assert!(
            report["out"][1]["err"]
                .as_str()
                .unwrap()
                .contains("invalid_params")
        );
        assert!(
            report["out"][2]["err"]
                .as_str()
                .unwrap()
                .contains("invalid_params")
        );
        assert!(report["out"][3]["err"].as_str().unwrap().contains("denied"));
        assert_eq!(report["out"][4]["ok"], true);
        assert_eq!(report["out"][4]["data"]["seq"], 0);
        assert_eq!(report["out"][4]["data"]["result"]["echo"]["count"], 42);
        assert!(invoked.load(Ordering::SeqCst));
    }

    const CONCURRENCY_PROBE_SCRIPT: &str = r#"
const bridge = globalThis.__byokViewHost;
for (let i = 0; i < 16; i += 1) {
  void bridge.callHost("plugin.call", JSON.stringify({ method: "slow" })).catch(() => {});
}
bridge.sendUi(JSON.stringify({
  type: "ui.render",
  version: 1,
  viewId: "main",
  rev: 1,
  tree: { type: "Button", props: { label: "probe" }, events: { onPress: "probe17" } }
}));
let rev = 1;
bridge.onHostMessage(async raw => {
  const msg = JSON.parse(raw);
  if (msg.type === "ui.event" && msg.handlerId === "probe17") {
    let err = "";
    try {
      await bridge.callHost("plugin.call", JSON.stringify({ method: "slow" }));
    } catch (e) {
      err = String(e?.message ?? e);
    }
    rev += 1;
    bridge.sendUi(JSON.stringify({
      type: "ui.patch",
      version: 1,
      viewId: "main",
      baseRev: 1,
      rev,
      ops: [{ op: "update", path: "root", props: { label: err } }]
    }));
  }
});
"#;

    const SUB_OPEN_URL_RESYNC_SCRIPT: &str = r#"
const bridge = globalThis.__byokViewHost;
const seen = [];
let rev = 1;
bridge.onHostMessage(async raw => {
  const msg = JSON.parse(raw);
  if (msg.type === "plugin.event") {
    seen.push(msg);
    return;
  }
  if (msg.type === "ui.resync") {
    rev = msg.expectedRev + 1;
    bridge.sendUi(JSON.stringify({
      type: "ui.render",
      version: 1,
      viewId: "main",
      rev,
      tree: { type: "Text", props: { role: "header" }, children: [JSON.stringify({ resynced: true, seen })] }
    }));
    return;
  }
  if (msg.type === "ui.event" && msg.handlerId === "trigger") {
    const small = JSON.parse(await bridge.callHost("plugin.call", JSON.stringify({ method: "small" })));
    let hugeErr = "";
    try { await bridge.callHost("plugin.call", JSON.stringify({ method: "huge" })); } catch (e) { hugeErr = String(e?.message ?? e); }
    let schemeErr = "";
    try { await bridge.callHost("plugin.openUrl", JSON.stringify({ url: "file:///etc/passwd" })); } catch (e) { schemeErr = String(e?.message ?? e); }
    let hostErr = "";
    try { await bridge.callHost("plugin.openUrl", JSON.stringify({ url: "https://other.example.com" })); } catch (e) { hostErr = String(e?.message ?? e); }
    await bridge.callHost("plugin.openUrl", JSON.stringify({ url: "https://allowed.example.com/auth" }));
    bridge.sendUi(JSON.stringify({
      type: "ui.patch",
      version: 1,
      viewId: "main",
      baseRev: rev,
      rev: rev + 1,
      ops: [{ op: "update", path: "root", props: { label: JSON.stringify({ seen, small, hugeErr, schemeErr, hostErr }) } }]
    }));
    rev += 1;
    bridge.sendUi(JSON.stringify({
      type: "ui.patch",
      version: 1,
      viewId: "main",
      baseRev: 999,
      rev: 1000,
      ops: []
    }));
  }
});
(async () => {
  await bridge.callHost("plugin.sub", JSON.stringify({ events: ["accounts.changed"] }));
  bridge.sendUi(JSON.stringify({
    type: "ui.render",
    version: 1,
    viewId: "main",
    rev: 1,
    tree: { type: "Button", props: { label: "subReady" }, events: { onPress: "trigger" } }
  }));
})();
"#;

    #[tokio::test]
    async fn concurrency_limit_and_view_close_cancels_in_flight_calls() {
        let gate = Arc::new(Notify::new());
        let gate_clone = Arc::clone(&gate);
        let cancelled_count = Arc::new(AtomicU64::new(0));
        let cancelled_counter = Arc::clone(&cancelled_count);
        let started_count = Arc::new(AtomicU64::new(0));
        let started_notify = Arc::new(Notify::new());
        let started_clone = Arc::clone(&started_count);
        let started_notify_clone = Arc::clone(&started_notify);

        let registry = Arc::new(PluginViewRegistry::with_runner(Arc::new(
            move |_plugin, _method, _params, cancel| {
                let gate = Arc::clone(&gate_clone);
                let counter = Arc::clone(&cancelled_counter);
                let started = Arc::clone(&started_clone);
                let notify = Arc::clone(&started_notify_clone);
                Box::pin(async move {
                    if started.fetch_add(1, Ordering::SeqCst) + 1 == 16 {
                        notify.notify_one();
                    }
                    let watch = cancel.clone();
                    let watch_counter = Arc::clone(&counter);
                    tokio::spawn(async move {
                        watch.cancelled().await;
                        watch_counter.fetch_add(1, Ordering::SeqCst);
                    });
                    tokio::select! {
                        () = cancel.cancelled() => Err(Error::Cancelled),
                        () = gate.notified() => Ok(json!({ "done": true })),
                    }
                })
            },
        )));

        let manifest = test_manifest(&json!([{ "id": "slow" }]), &[]);
        let guard = registry
            .open_session_guard(
                Arc::clone(&manifest),
                "main",
                CONCURRENCY_PROBE_SCRIPT.into(),
            )
            .unwrap();

        let _render = poll_until(&registry, guard.session_id(), |v| v["type"] == "ui.render").await;
        tokio::time::timeout(Duration::from_secs(5), started_notify.notified())
            .await
            .expect("16 calls should start");

        registry.dispatch_view_event(guard.session_id(), 1, "root", "probe17", &json!({}));
        let patch = poll_until(&registry, guard.session_id(), |v| v["type"] == "ui.patch").await;
        assert!(
            patch["ops"][0]["props"]["label"]
                .as_str()
                .unwrap()
                .contains("busy")
        );

        drop(guard);
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert_eq!(cancelled_count.load(Ordering::SeqCst), 16);

        let next_guard = registry
            .open_session_guard(
                manifest,
                "main",
                r#"
                const bridge = globalThis.__byokViewHost;
                bridge.callHost("plugin.call", JSON.stringify({ method: "slow" })).then(res => {
                  bridge.sendUi(JSON.stringify({
                    type: "ui.render",
                    version: 1,
                    viewId: "main",
                    rev: 1,
                    tree: { type: "Text", children: [res] }
                  }));
                });
                "#
                .into(),
            )
            .unwrap();
        let _ready = poll_until(&registry, next_guard.session_id(), |v| v["type"] == "ready").await;
        tokio::time::sleep(Duration::from_millis(20)).await;
        gate.notify_waiters();
        let recovered = poll_until(&registry, next_guard.session_id(), |v| {
            v["type"] == "ui.render"
        })
        .await;
        assert!(
            recovered["tree"]["children"][0]
                .as_str()
                .unwrap()
                .contains("done")
        );
    }

    #[tokio::test]
    async fn sub_filters_events_advances_seq_open_url_payload_and_resync_limits() {
        let big = "x".repeat(MAX_BRIDGE_PAYLOAD_BYTES + 32);
        let big_clone = big.clone();
        let registry = Arc::new(PluginViewRegistry::with_runner(Arc::new(
            move |_plugin, method, _params, _cancel| {
                let huge = big_clone.clone();
                Box::pin(async move {
                    if method == "huge" {
                        Ok(json!({ "blob": huge }))
                    } else {
                        Ok(json!({ "ok": true }))
                    }
                })
            },
        )));

        let opened_urls = Arc::new(Mutex::new(Vec::<String>::new()));
        let opened_clone = Arc::clone(&opened_urls);
        registry.set_url_opener(Arc::new(move |url| {
            opened_clone.lock().push(url.to_owned());
            Ok(())
        }));

        let manifest = test_manifest(
            &json!([{ "id": "small" }, { "id": "huge" }]),
            &["allowed.example.com"],
        );
        let guard = registry
            .open_session_guard(manifest, "main", SUB_OPEN_URL_RESYNC_SCRIPT.into())
            .unwrap();

        let _initial =
            poll_until(&registry, guard.session_id(), |v| v["type"] == "ui.render").await;

        registry
            .emit(
                "dev.example.bridge",
                "unsubscribed.event",
                &json!({ "n": 0 }),
            )
            .unwrap();
        assert_eq!(registry.current_seq("dev.example.bridge"), 0);

        registry
            .emit("dev.example.bridge", "accounts.changed", &json!({ "n": 2 }))
            .unwrap();
        assert_eq!(registry.current_seq("dev.example.bridge"), 1);

        // A future rev is dropped; the in-sync event runs once.
        registry.dispatch_view_event(guard.session_id(), 2, "root", "trigger", &json!({}));
        registry.dispatch_view_event(guard.session_id(), 1, "root", "trigger", &json!({}));

        let patch = poll_until(&registry, guard.session_id(), |v| v["type"] == "ui.patch").await;
        let report: JsonValue =
            serde_json::from_str(patch["ops"][0]["props"]["label"].as_str().unwrap()).unwrap();
        assert_eq!(report["seen"].as_array().unwrap().len(), 1);
        assert_eq!(report["seen"][0]["event"], "accounts.changed");
        assert_eq!(report["seen"][0]["seq"], 1);
        assert_eq!(report["small"]["seq"], 1);
        assert!(
            report["hugeErr"]
                .as_str()
                .unwrap()
                .contains("payload_too_large")
        );
        assert!(report["schemeErr"].as_str().unwrap().contains("denied"));
        assert!(report["hostErr"].as_str().unwrap().contains("denied"));
        assert_eq!(
            opened_urls.lock().as_slice(),
            &["https://allowed.example.com/auth"]
        );

        let resynced = poll_until(&registry, guard.session_id(), |v| {
            v["type"] == "ui.render" && v["rev"] == 3
        })
        .await;
        let resynced_payload: JsonValue =
            serde_json::from_str(resynced["tree"]["children"][0].as_str().unwrap()).unwrap();
        assert_eq!(resynced_payload["resynced"], true);
        assert_eq!(registry.current_rev(guard.session_id()), 3);
    }

    #[tokio::test]
    async fn isolated_ui_vm_denies_imports_ambient_apis_and_bounds_cpu_and_memory() {
        let registry = Arc::new(PluginViewRegistry::with_runner(Arc::new(
            |_plugin, _method, _params, _cancel| Box::pin(async { Ok(json!({ "ok": true })) }),
        )));
        let manifest = test_manifest(&json!([]), &[]);

        // Static host/nsh import fails
        let guard_import = registry
            .open_session_guard(
                Arc::clone(&manifest),
                "main",
                r#"import { Harness } from "cursor-byok-next/native"; new Harness();"#.into(),
            )
            .unwrap();
        let err_frame = poll_until(&registry, guard_import.session_id(), |v| {
            v["type"] == "error"
        })
        .await;
        assert_eq!(err_frame["fatal"], true);
        drop(guard_import);

        // Capability absence check
        let guard_caps = registry
            .open_session_guard(
                Arc::clone(&manifest),
                "main",
                r#"
                globalThis.__byokViewHost.sendUi(JSON.stringify({
                  type: "ui.render",
                  version: 1,
                  viewId: "main",
                  rev: 1,
                  tree: {
                    type: "Text",
                    children: [JSON.stringify([typeof fetch, typeof process, typeof require, typeof WebSocket, typeof performance?.now])]
                  }
                }));
                "#
                .into(),
            )
            .unwrap();
        let render = poll_until(&registry, guard_caps.session_id(), |v| {
            v["type"] == "ui.render"
        })
        .await;
        assert_eq!(
            render["tree"]["children"][0],
            r#"["undefined","undefined","undefined","undefined","function"]"#
        );
        drop(guard_caps);

        // OOM termination
        let guard_oom = registry
            .open_session_guard(
                Arc::clone(&manifest),
                "main",
                r"
                const chunks = [];
                while (true) {
                  chunks.push(new Uint8Array(4 * 1024 * 1024));
                }
                "
                .into(),
            )
            .unwrap();
        let oom = poll_until(&registry, guard_oom.session_id(), |v| v["type"] == "error").await;
        assert_eq!(oom["fatal"], true);
        drop(guard_oom);

        // Infinite loop CPU limit termination
        let guard_loop = registry
            .open_session_guard(manifest, "main", "while (true) {}".into())
            .unwrap();
        let loop_err = tokio::time::timeout(FRAME_TIMEOUT, async {
            loop {
                let frames = registry.poll_session(guard_loop.session_id()).await;
                if let Some(err) = frames
                    .iter()
                    .filter_map(|raw| serde_json::from_str::<JsonValue>(raw).ok())
                    .find(|v| v["type"] == "error")
                {
                    break err;
                }
            }
        })
        .await
        .expect("infinite loop must trigger load budget failure");
        assert_eq!(loop_err["fatal"], true);
    }

    #[tokio::test]
    async fn dispatch_view_event_rejects_future_unmatched_and_forged_events_and_resync_recovers() {
        let registry = Arc::new(PluginViewRegistry::with_runner(Arc::new(
            |_plugin, _method, _params, _cancel| Box::pin(async { Ok(json!({ "ok": true })) }),
        )));
        let manifest = test_manifest(&json!([]), &[]);
        let guard = registry
            .open_session_guard(
                manifest,
                "main",
                r#"
                const bridge = globalThis.__byokViewHost;
                let rev = 1;
                bridge.onHostMessage(raw => {
                  const msg = JSON.parse(raw);
                  if (msg.type === "ui.resync") {
                    rev = msg.expectedRev + 1;
                    bridge.sendUi(JSON.stringify({
                      type: "ui.render",
                      version: 1,
                      viewId: "main",
                      rev,
                      tree: { type: "Button", props: { label: "resynced" }, events: { onPress: "h_ok" } }
                    }));
                    return;
                  }
                  if (msg.type === "ui.event") {
                    rev += 1;
                    bridge.sendUi(JSON.stringify({
                      type: "ui.patch",
                      version: 1,
                      viewId: "main",
                      baseRev: rev - 1,
                      rev,
                      ops: [{ op: "update", path: "root/btn", props: { label: `${msg.nodeId}:${msg.handlerId}` } }]
                    }));
                  }
                });
                bridge.sendUi(JSON.stringify({
                  type: "ui.render",
                  version: 1,
                  viewId: "main",
                  rev: 1,
                  tree: {
                    type: "Stack",
                    children: [
                      { type: "Button", key: "btn", props: { label: "Go" }, events: { onPress: "h_go" } },
                      { type: "Button", key: "other", props: { label: "Other" }, events: { onPress: "h_other" } }
                    ]
                  }
                }));
                "#
                .into(),
            )
            .unwrap();

        let _initial =
            poll_until(&registry, guard.session_id(), |v| v["type"] == "ui.render").await;

        // Forward rev, unknown node, and a handler forged from a sibling are all dropped before
        // reaching the VM.
        registry.dispatch_view_event(guard.session_id(), 2, "root/btn", "h_go", &json!({}));
        registry.dispatch_view_event(guard.session_id(), 1, "root/missing", "h_go", &json!({}));
        registry.dispatch_view_event(guard.session_id(), 1, "root/btn", "h_other", &json!({}));
        // A trailing rev is accepted when the handler is still bound: the host may not have
        // polled the latest patch yet. This event reaches the VM first and sets the label.
        registry.dispatch_view_event(guard.session_id(), 0, "root/stale", "h_go", &json!({}));

        let patch = poll_until(&registry, guard.session_id(), |v| v["type"] == "ui.patch").await;
        assert_eq!(patch["ops"][0]["props"]["label"], "root/stale:h_go");

        // Frontend-initiated resync triggers fresh ui.render
        registry.request_resync(guard.session_id());
        let resynced = poll_until(&registry, guard.session_id(), |v| {
            v["type"] == "ui.render" && v["rev"] == 3
        })
        .await;
        assert_eq!(resynced["tree"]["props"]["label"], "resynced");

        // Second consecutive frontend resync without an intervening successful patch emits fatal error
        registry.request_resync(guard.session_id());
        let fatal = poll_until(&registry, guard.session_id(), |v| v["type"] == "error").await;
        assert_eq!(fatal["fatal"], true);
    }

    #[test]
    fn idle_vm_receives_ui_closed_once_and_runs_unmount_cleanup_on_close() {
        let (ready_tx, ready_rx) = std_mpsc::channel();
        let sent_frames = Arc::new(Mutex::new(Vec::<JsonValue>::new()));
        let sent_clone = Arc::clone(&sent_frames);
        let errors = Arc::new(Mutex::new(Vec::<String>::new()));
        let errors_clone = Arc::clone(&errors);

        let handle = spawn_ui_vm(
            r#"
            const bridge = globalThis.__byokViewHost;
            let closedCount = 0;
            bridge.onHostMessage(raw => {
              const msg = JSON.parse(raw);
              if (msg.type === "ui.closed") {
                closedCount += 1;
                bridge.sendUi(JSON.stringify({
                  type: "ui.closed.ack",
                  viewId: msg.viewId,
                  count: closedCount,
                }));
                setTimeout(() => {
                  bridge.sendUi(JSON.stringify({
                    type: "ui.cleanup.ran",
                    viewId: msg.viewId,
                  }));
                }, 0);
              }
            });
            "#
            .into(),
            r#"{"pluginId":"dev.example.close","viewId":"main"}"#.into(),
            VmCallbacks {
                on_ready: Arc::new(move || {
                    let _ = ready_tx.send(());
                }),
                on_error: Arc::new(move |msg, _fatal| {
                    errors_clone.lock().push(msg);
                }),
                send_ui: Arc::new(move |frame_json| {
                    let parsed: JsonValue =
                        serde_json::from_str(&frame_json).expect("valid frame JSON");
                    sent_clone.lock().push(parsed);
                }),
                call_host: Arc::new(|_, _, _, _| {}),
            },
            Arc::new(AtomicBool::new(false)),
        )
        .unwrap();

        ready_rx
            .recv_timeout(FRAME_TIMEOUT)
            .expect("idle VM should become ready");

        handle.close("main");
        handle.close("main");
        handle.join();

        assert!(
            errors.lock().is_empty(),
            "unexpected errors: {:?}",
            *errors.lock()
        );
        let frames = sent_frames.lock();
        let closed_acks: Vec<&JsonValue> = frames
            .iter()
            .filter(|frame| frame["type"] == "ui.closed.ack")
            .collect();
        assert_eq!(
            closed_acks.len(),
            1,
            "expected single ui.closed delivery: {frames:?}"
        );
        assert_eq!(closed_acks[0]["viewId"], "main");
        assert_eq!(closed_acks[0]["count"], 1);

        let cleanups: Vec<&JsonValue> = frames
            .iter()
            .filter(|frame| frame["type"] == "ui.cleanup.ran")
            .collect();
        assert_eq!(
            cleanups.len(),
            1,
            "expected unmount cleanup timer to run: {frames:?}"
        );
        assert_eq!(cleanups[0]["viewId"], "main");
    }

    #[test]
    fn busy_vm_exits_within_close_budget_on_close() {
        // Case 1: busy in module evaluation (normally bounded by 10s VIEW_LOAD_BUDGET).
        let load_errors = Arc::new(Mutex::new(Vec::<String>::new()));
        let load_errors_clone = Arc::clone(&load_errors);
        let load_handle = spawn_ui_vm(
            "while (true) {}".into(),
            "{}".into(),
            VmCallbacks {
                on_ready: Arc::new(|| {}),
                on_error: Arc::new(move |msg, _fatal| {
                    load_errors_clone.lock().push(msg);
                }),
                send_ui: Arc::new(|_| {}),
                call_host: Arc::new(|_, _, _, _| {}),
            },
            Arc::new(AtomicBool::new(false)),
        )
        .unwrap();

        let started = Instant::now();
        load_handle.close("main");
        load_handle.join();
        let load_elapsed = started.elapsed();
        assert!(
            load_elapsed < CLOSE_BUDGET + Duration::from_secs(1) && load_elapsed < VIEW_CALL_BUDGET,
            "busy load VM took too long to exit: {load_elapsed:?}"
        );
        assert!(
            load_errors.lock().is_empty(),
            "force-stopped VM should not emit error: {:?}",
            *load_errors.lock()
        );

        // Case 2: ready VM busy in a frame handler (normally bounded by 2s VIEW_CALL_BUDGET).
        let (ready_tx, ready_rx) = std_mpsc::channel();
        let (entered_tx, entered_rx) = std_mpsc::channel();
        let call_errors = Arc::new(Mutex::new(Vec::<String>::new()));
        let call_errors_clone = Arc::clone(&call_errors);
        let call_handle = spawn_ui_vm(
            r#"
            const bridge = globalThis.__byokViewHost;
            bridge.onHostMessage(raw => {
              const msg = JSON.parse(raw);
              if (msg.type === "hang") {
                bridge.sendUi("entered");
                while (true) {}
              }
            });
            "#
            .into(),
            "{}".into(),
            VmCallbacks {
                on_ready: Arc::new(move || {
                    let _ = ready_tx.send(());
                }),
                on_error: Arc::new(move |msg, _fatal| {
                    call_errors_clone.lock().push(msg);
                }),
                send_ui: Arc::new(move |frame| {
                    if frame == "entered" {
                        let _ = entered_tx.send(());
                    }
                }),
                call_host: Arc::new(|_, _, _, _| {}),
            },
            Arc::new(AtomicBool::new(false)),
        )
        .unwrap();

        ready_rx
            .recv_timeout(FRAME_TIMEOUT)
            .expect("VM should become ready");
        call_handle.send(VmInbound::Frame(r#"{"type":"hang"}"#.into()));
        entered_rx
            .recv_timeout(FRAME_TIMEOUT)
            .expect("VM should enter busy handler");

        let started = Instant::now();
        call_handle.close("main");
        call_handle.join();
        let call_elapsed = started.elapsed();
        assert!(
            call_elapsed < CLOSE_BUDGET + Duration::from_secs(1) && call_elapsed < VIEW_CALL_BUDGET,
            "busy handler VM took too long to exit: {call_elapsed:?}"
        );
        assert!(
            call_errors.lock().is_empty(),
            "force-stopped VM should not emit error: {:?}",
            *call_errors.lock()
        );
    }

    const BURST_PATCH_SCRIPT: &str = r#"
    const bridge = globalThis.__byokViewHost;
    let rev = 1;
    const nodes = [];
    for (let i = 0; i < 15; i += 1) {
      nodes.push({ type: "Text", key: `t${i}`, children: ["init"] });
    }
    bridge.onHostMessage(raw => {
      const msg = JSON.parse(raw);
      if (msg.type === "plugin.event" && msg.event === "burst") {
        const chunk = `${msg.payload.i}:`.padEnd(14000, "x");
        const ops = [];
        for (let i = 0; i < 15; i += 1) {
          ops.push({ op: "text", path: `root/t${i}/0`, value: chunk });
        }
        rev += 1;
        bridge.sendUi(JSON.stringify({
          type: "ui.patch",
          version: 1,
          viewId: "main",
          baseRev: rev - 1,
          rev,
          ops,
        }));
      }
    });
    (async () => {
      await bridge.callHost("plugin.sub", JSON.stringify({ events: ["burst"] }));
      bridge.sendUi(JSON.stringify({
        type: "ui.render",
        version: 1,
        viewId: "main",
        rev: 1,
        tree: { type: "Stack", children: nodes }
      }));
    })();
    "#;

    #[tokio::test]
    async fn business_bridge_is_scoped_to_the_session_plugin_and_rejects_bad_params() {
        let calls = Arc::new(Mutex::new(Vec::<JsonValue>::new()));
        let seen = Arc::clone(&calls);
        let registry = Arc::new(PluginViewRegistry::with_business(
            Arc::new(|_plugin, _method, _params, _cancel| {
                Box::pin(async { Ok(json!({ "ok": true })) })
            }),
            Arc::new(move |plugin_id, operation, params, _cancel| {
                seen.lock()
                    .push(json!({ "plugin": plugin_id, "operation": operation, "params": params }));
                Box::pin(async move {
                    Ok(json!({
                        "runtimeReady": true,
                        "runtimeError": null,
                        "providers": [],
                        "resources": [],
                    }))
                })
            }),
        ));
        let manifest = test_manifest(&json!([]), &[]);

        let guard = registry
            .open_session_guard(
                Arc::clone(&manifest),
                "main",
                r#"
                const bridge = globalThis.__byokViewHost;
                async function run() {
                  const out = [];
                  for (const call of [
                    { operation: "install", params: {} },
                    { operation: "submit", params: { resourceType: "gateway", methodId: "connect", values: { "api-key": "plain" } } },
                    { operation: "submit", params: { resourceType: "gateway", methodId: "connect", values: { "api-key": 1 } } },
                    { operation: "submit", params: { resourceType: "gateway", methodId: "connect", values: {}, pluginId: "dev.example.other" } },
                    { operation: "refresh", params: { providerId: "magpie" } },
                  ]) {
                    try {
                      out.push({ ok: true, reply: JSON.parse(await bridge.callHost("plugin.business", JSON.stringify(call))) });
                    } catch (e) {
                      out.push({ ok: false, err: String(e?.message ?? e) });
                    }
                  }
                  bridge.sendUi(JSON.stringify({
                    type: "ui.render",
                    version: 1,
                    viewId: "main",
                    rev: 1,
                    tree: { type: "Text", children: [JSON.stringify(out)] }
                  }));
                }
                void run();
                "#
                .into(),
            )
            .unwrap();

        let frame = poll_until(&registry, guard.session_id(), |v| v["type"] == "ui.render").await;
        let report: JsonValue =
            serde_json::from_str(frame["tree"]["children"][0].as_str().unwrap()).unwrap();
        assert!(
            report[0]["err"].as_str().unwrap().contains("denied"),
            "unknown operation must be denied: {report}"
        );
        assert_eq!(report[1]["ok"], true);
        assert_eq!(report[1]["reply"]["ok"], true);
        assert_eq!(report[1]["reply"]["seq"], 1);
        assert_eq!(report[1]["reply"]["snapshot"]["runtimeReady"], true);
        assert!(
            report[2]["err"]
                .as_str()
                .unwrap()
                .contains("invalid_params")
        );
        assert!(
            report[3]["err"]
                .as_str()
                .unwrap()
                .contains("invalid_params")
        );
        assert_eq!(report[4]["ok"], true);
        assert_eq!(report[4]["reply"]["seq"], 2);

        let recorded = calls.lock().clone();
        assert_eq!(recorded.len(), 2, "only valid calls reach the host");
        assert_eq!(recorded[0]["plugin"], "dev.example.bridge");
        assert_eq!(recorded[0]["operation"], "submit");
        assert_eq!(recorded[1]["operation"], "refresh");
        assert!(
            !serde_json::to_string(&recorded)
                .unwrap()
                .contains("dev.example.other"),
            "a requested pluginId must not reach the host"
        );
    }

    #[tokio::test]
    async fn outbound_queue_overflow_bounds_backlog_and_ends_session_for_paused_consumer() {
        let registry = Arc::new(PluginViewRegistry::with_runner(Arc::new(
            |_plugin, _method, _params, _cancel| Box::pin(async { Ok(json!({ "ok": true })) }),
        )));
        let manifest = test_manifest(&json!([]), &[]);
        let guard = registry
            .open_session_guard(Arc::clone(&manifest), "main", BURST_PATCH_SCRIPT.into())
            .unwrap();

        let _initial =
            poll_until(&registry, guard.session_id(), |v| v["type"] == "ui.render").await;

        // Pause consumption and continuously emit legal ~210 KiB ui.patch frames past the 4 MiB budget.
        let mut max_queued = 0_usize;
        let ended = tokio::time::timeout(Duration::from_secs(10), async {
            for i in 0..64 {
                registry
                    .emit("dev.example.bridge", "burst", &json!({ "i": i }))
                    .unwrap();
                tokio::time::sleep(Duration::from_millis(5)).await;
                let queued = registry.outbound_queued_bytes(guard.session_id());
                assert!(
                    queued <= MAX_OUTBOUND_QUEUE_BYTES,
                    "outbound backlog {queued} exceeded budget {MAX_OUTBOUND_QUEUE_BYTES}"
                );
                max_queued = max_queued.max(queued);
                if registry.is_session_ended(guard.session_id()) {
                    return true;
                }
            }
            false
        })
        .await
        .expect("timed out waiting for outbound overflow");
        assert!(
            ended,
            "expected session to end after exceeding 4 MiB budget"
        );
        assert!(
            max_queued > 1024 * 1024 && max_queued <= MAX_OUTBOUND_QUEUE_BYTES,
            "expected backlog to accumulate within budget before overflow, got {max_queued}"
        );

        // Further events must be ignored once the session ended.
        let bytes_after_end = registry.outbound_queued_bytes(guard.session_id());
        registry
            .emit("dev.example.bridge", "burst", &json!({ "i": 999 }))
            .unwrap();
        tokio::time::sleep(Duration::from_millis(20)).await;
        assert_eq!(
            registry.outbound_queued_bytes(guard.session_id()),
            bytes_after_end
        );

        // Consumer resumes and clearly observes fatal session termination, then EOF.
        let frames = registry.poll_session(guard.session_id()).await;
        assert_eq!(
            frames.len(),
            1,
            "expected only terminal error frame: {frames:?}"
        );
        let err: JsonValue = serde_json::from_str(&frames[0]).expect("valid error JSON");
        assert_eq!(err["type"], "error");
        assert_eq!(err["fatal"], true);
        assert!(
            err["message"]
                .as_str()
                .is_some_and(|m| m.contains("outbound_overflow"))
        );

        let eof = registry.poll_session(guard.session_id()).await;
        assert!(
            eof.is_empty(),
            "expected closed session EOF after error: {eof:?}"
        );

        // Session can be reloaded cleanly for the same plugin.
        drop(guard);
        let reloaded = registry
            .open_session_guard(
                manifest,
                "main",
                r#"
                globalThis.__byokViewHost.sendUi(JSON.stringify({
                  type: "ui.render",
                  version: 1,
                  viewId: "main",
                  rev: 1,
                  tree: { type: "Text", children: ["reloaded"] }
                }));
                "#
                .into(),
            )
            .unwrap();
        let render = poll_until(&registry, reloaded.session_id(), |v| {
            v["type"] == "ui.render"
        })
        .await;
        assert_eq!(render["tree"]["children"][0], "reloaded");
    }
}
