export type PrototypeScenario = "normal" | "loop" | "oom";

/**
 * Precompiled NSH JS bundle for Stage 1 prototype verification:
 * exercises `host.params`, `host.call("plugin.call")`, `host.on("plugin.event")`,
 * keyboard input, and runtime isolation probes (`fetch`, `openUrl`, `nativeModule`,
 * `nativeComponent("plugin-nsh-view")`, non-`plugin.*` `host.call`).
 */
export const PROTOTYPE_NORMAL_BUNDLE = `
import { append, bindProp, component, element, insert, prop, text } from "nsh:rt";
import { host, locale, mount, nativeComponent, nativeModule, openUrl, setColorScheme, signal } from "nsh";
import { Button, Input } from "nsh/base";

if (host.params.appearance === "light" || host.params.appearance === "dark") {
  setColorScheme(host.params.appearance);
}

const Nested = nativeComponent("plugin-nsh-view", {});

function PrototypeChild() {
  const count = signal(0);
  const note = signal("");
  const status = signal("Ready inside isolated NSH child engine");
  const probeSummary = signal("Not run yet");
  const events = signal(0);

  host.on("plugin.event", (payload) => {
    events.set(events() + 1);
    status.set("Event #" + events() + ": " + JSON.stringify(payload));
  });

  const pingHost = async () => {
    try {
      const res = await host.call("plugin.call", {
        method: "demo.ping",
        params: { count: count(), note: note() },
      });
      status.set("plugin.call ok: seq=" + res.seq + " pong=" + String(res.result?.pong));
    } catch (e) {
      status.set("plugin.call failed: " + String(e));
    }
  };

  const emitNotify = async () => {
    try {
      await host.call("plugin.call", {
        method: "demo.notify",
        params: { count: count(), note: note() },
      });
    } catch (e) {
      status.set("demo.notify failed: " + String(e));
    }
  };

  const runProbes = async () => {
    const checks = [];
    try {
      await fetch("https://example.com");
      checks.push("fetch:FAIL");
    } catch (e) {
      checks.push("fetch:" + (e?.code ?? "denied"));
    }
    try {
      await openUrl("https://example.com");
      checks.push("openUrl:FAIL");
    } catch (e) {
      checks.push("openUrl:" + (e?.code ?? "denied"));
    }
    try {
      nativeModule("cursor-byok-next/native");
      checks.push("nativeModule:FAIL");
    } catch (_e) {
      checks.push("nativeModule:BLOCKED");
    }
    try {
      await host.call("cursor.status", {});
      checks.push("host.cursor:FAIL");
    } catch (e) {
      checks.push("host.cursor:" + (e?.code ?? "denied"));
    }
    probeSummary.set(checks.join(" | "));
  };

  const root = element("view");
  prop(root, "class", "flex-1 gap-3 bg-background p-4");

  const card = element("view");
  prop(card, "class", "gap-3 rounded-(--radius-lg) border border-border bg-card p-4");

  const title = element("text");
  prop(title, "role", "header");
  prop(title, "class", "text-base font-semibold text-foreground");
  insert(title, "Isolated NSH Child View (" + String(host.params.viewId ?? "prototype") + ")");

  const meta = element("text");
  prop(meta, "class", "text-xs text-muted-foreground");
  insert(meta, () => "pluginId=" + String(host.params.pluginId ?? "") + " · locale=" + locale() + " · count=" + count());

  const input = component(Input, {
    get value() { return note(); },
    placeholder: "Type here to test child focus & keyboard input…",
    class: "min-h-8 rounded-(--radius) border border-input bg-background px-3 py-2 text-sm text-foreground",
    onChange: ({ value }) => note.set(value),
  });

  const row = element("view");
  prop(row, "class", "flex-row flex-wrap gap-2");

  const btnInc = component(Button, {
    class: "rounded-(--radius) bg-primary px-3 py-1.5",
    onPress: () => count.set(count() + 1),
    get children() {
      const t = element("text");
      prop(t, "class", "text-xs text-primary-foreground");
      insert(t, () => "Count +1 (" + count() + ")");
      return t;
    },
  });

  const btnPing = component(Button, {
    class: "rounded-(--radius) border border-border bg-secondary px-3 py-1.5",
    onPress: () => void pingHost(),
    get children() {
      const t = element("text");
      prop(t, "class", "text-xs text-secondary-foreground");
      insert(t, "Ping Host");
      return t;
    },
  });

  const btnNotify = component(Button, {
    class: "rounded-(--radius) border border-border bg-secondary px-3 py-1.5",
    onPress: () => void emitNotify(),
    get children() {
      const t = element("text");
      prop(t, "class", "text-xs text-secondary-foreground");
      insert(t, "Emit Event");
      return t;
    },
  });

  const btnProbe = component(Button, {
    class: "rounded-(--radius) border border-border bg-secondary px-3 py-1.5",
    onPress: () => void runProbes(),
    get children() {
      const t = element("text");
      prop(t, "class", "text-xs text-secondary-foreground");
      insert(t, "Run Isolation Probes");
      return t;
    },
  });

  append(row, btnInc);
  append(row, btnPing);
  append(row, btnNotify);
  append(row, btnProbe);

  const statusText = element("text");
  prop(statusText, "class", "text-xs text-foreground");
  insert(statusText, status);

  const probeText = element("text");
  prop(probeText, "class", "font-mono text-xs text-muted-foreground");
  insert(probeText, probeSummary);

  const nestedBox = component(Nested, { class: "h-1 w-1" });

  append(card, title);
  append(card, meta);
  append(card, input);
  append(card, row);
  append(card, statusText);
  append(card, probeText);
  append(card, nestedBox);
  append(root, card);
  return root;
}

mount(PrototypeChild);
`;

export const PROTOTYPE_LOOP_BUNDLE = `
while (true) {}
`;

export const PROTOTYPE_OOM_BUNDLE = `
const chunks = [];
while (true) {
  chunks.push(new Uint8Array(4 * 1024 * 1024));
}
`;

export function prototypeBundleCode(scenario: PrototypeScenario): string {
  if (scenario === "loop") return PROTOTYPE_LOOP_BUNDLE;
  if (scenario === "oom") return PROTOTYPE_OOM_BUNDLE;
  return PROTOTYPE_NORMAL_BUNDLE;
}
