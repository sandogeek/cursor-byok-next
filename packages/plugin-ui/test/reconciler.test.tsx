import assert from "node:assert/strict";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import test from "node:test";
import { execFileSync } from "node:child_process";
import { useEffect, useState } from "react";
import {
  Button,
  Field,
  Form,
  Input,
  List,
  ListItem,
  Stack,
  Text,
  createRoot,
  plugin,
  useHostParams,
  usePluginEvent,
  type HostParams,
  type JsonValue,
  type UiInboundMessage,
  type UiOutboundMessage,
  type ViewTransport,
} from "../src/index.ts";
import { __setCoalescingForTest } from "../src/reconciler.ts";

function createMockTransport(params: HostParams = { pluginId: "dev.example.test", viewId: "main" }) {
  const sent: UiOutboundMessage[] = [];
  const listeners = new Set<(message: UiInboundMessage) => void>();
  const hostCalls: Array<{ method: string; payload: Record<string, JsonValue> }> = [];
  let callImpl: (method: string, payload: Record<string, JsonValue>) => Promise<JsonValue> = async (
    method,
    payload,
  ) => {
    if (method === "plugin.sub") return { ok: true, events: payload.events ?? [] };
    return { ok: true, seq: 1, result: { echoed: payload } };
  };

  const transport: ViewTransport = {
    params,
    sendUi(message) {
      sent.push(structuredClone(message));
    },
    async callHost(method, payload) {
      hostCalls.push({ method, payload });
      return callImpl(method, payload);
    },
    onHostMessage(listener) {
      listeners.add(listener);
      return () => listeners.delete(listener);
    },
  };

  return {
    transport,
    sent,
    hostCalls,
    setCallImpl(fn: typeof callImpl) {
      callImpl = fn;
    },
    emit(message: UiInboundMessage) {
      for (const listener of listeners) listener(message);
    },
  };
}

async function flushMicrotasks(): Promise<void> {
  await new Promise((resolvePromise) => setTimeout(resolvePromise, 5));
}

test("reconciler emits ui.render then incremental ui.patch ops and handles events, resync, and close", async () => {
  __setCoalescingForTest(false);
  const mock = createMockTransport();
  const root = createRoot("main", mock.transport);
  let cleanedUp = false;

  function CounterView() {
    const [count, setCount] = useState(0);
    const [items, setItems] = useState<string[]>(["a", "b"]);
    const [text, setText] = useState("");
    const hostParams = useHostParams();
    const [lastNotice, setLastNotice] = useState("");

    usePluginEvent("items.updated", (frame) => {
      setLastNotice(String((frame.payload as { note?: string })?.note ?? ""));
    });

    useEffect(() => {
      return () => {
        cleanedUp = true;
      };
    }, []);

    return (
      <Form
        key="form"
        onSubmit={() => {
          void plugin.call("notes.save", { title: text });
        }}
      >
        <Text key="heading" variant="title">
          {`Count:${count}:${hostParams.locale ?? "en"}`}
        </Text>
        <Field key="field" label="Note">
          <Input key="input" value={text} onChange={(value) => setText(value)} />
        </Field>
        <Button key="inc" label="Increment" onPress={() => setCount((c) => c + 1)} />
        <Button key="reorder" label="Reorder" onPress={() => setItems(["b", "a", "c"])} />
        <Button key="trim" label="Trim" onPress={() => setItems(["b"])} />
        <List key="list">
          {items.map((item) => (
            <ListItem key={item} title={item} />
          ))}
        </List>
        {lastNotice ? <Text key="notice">{lastNotice}</Text> : null}
      </Form>
    );
  }

  root.render(<CounterView />);
  await flushMicrotasks();

  assert.equal(mock.sent.length, 1);
  const first = mock.sent[0]!;
  assert.equal(first.type, "ui.render");
  assert.equal(first.rev, 1);
  assert.equal(first.tree.type, "Stack");
  assert.equal(first.tree.children?.length, 1);
  const form = first.tree.children?.[0];
  assert.ok(form && typeof form !== "string");
  assert.equal(form.key, "form");
  assert.equal(typeof form.events?.onSubmit, "string");

  // Click Increment button via ui.event
  const incBtn = form.children?.find((c) => typeof c !== "string" && c.key === "inc");
  assert.ok(incBtn && typeof incBtn !== "string");
  const incHandlerId = incBtn.events?.onPress;
  assert.ok(incHandlerId);

  mock.emit({
    type: "ui.event",
    viewId: "main",
    rev: 1,
    nodeId: "root/form/inc",
    event: incHandlerId,
    data: {},
  });
  await flushMicrotasks();

  assert.equal(mock.sent.length, 2);
  const second = mock.sent[1]!;
  assert.equal(second.type, "ui.patch");
  assert.equal(second.baseRev, 1);
  assert.equal(second.rev, 2);
  assert.ok(second.ops.some((op) => op.op === "text" && op.path === "root/form/heading/0" && op.value === "Count:1:en"));

  // Typing into Input calls onChange with string value directly and updates Input.props.value
  const fieldNode = form.children?.find((c) => typeof c !== "string" && c.key === "field");
  assert.ok(fieldNode && typeof fieldNode !== "string");
  const inputNode = fieldNode.children?.[0];
  assert.ok(inputNode && typeof inputNode !== "string");
  const inputChangeId = inputNode.events?.onChange;
  assert.ok(inputChangeId);

  mock.emit({
    type: "ui.event",
    viewId: "main",
    rev: 2,
    nodeId: "root/form/field/input",
    event: inputChangeId,
    data: { value: "hello" },
  });
  await flushMicrotasks();

  const third = mock.sent[2]!;
  assert.equal(third.type, "ui.patch");
  assert.ok(
    third.ops.some(
      (op) => op.op === "update" && op.path === "root/form/field/input" && op.props?.value === "hello",
    ),
  );

  // Move & insert inside List
  const reorderBtn = form.children?.find((c) => typeof c !== "string" && c.key === "reorder");
  assert.ok(reorderBtn && typeof reorderBtn !== "string");
  mock.emit({
    type: "ui.event",
    viewId: "main",
    rev: 3,
    nodeId: "root/form/reorder",
    event: reorderBtn.events!.onPress!,
    data: {},
  });
  await flushMicrotasks();

  const fourth = mock.sent[3]!;
  assert.equal(fourth.type, "ui.patch");
  assert.ok(fourth.ops.some((op) => op.op === "move"));
  assert.ok(fourth.ops.some((op) => op.op === "insert"));

  // Remove items
  const trimBtn = form.children?.find((c) => typeof c !== "string" && c.key === "trim");
  assert.ok(trimBtn && typeof trimBtn !== "string");
  mock.emit({
    type: "ui.event",
    viewId: "main",
    rev: 4,
    nodeId: "root/form/trim",
    event: trimBtn.events!.onPress!,
    data: {},
  });
  await flushMicrotasks();

  const fifth = mock.sent[4]!;
  assert.equal(fifth.type, "ui.patch");
  assert.ok(fifth.ops.some((op) => op.op === "remove"));

  // plugin.env and plugin.event update tree via ui.patch
  mock.emit({ type: "plugin.env", locale: "zh-CN" });
  mock.emit({ type: "plugin.event", event: "items.updated", seq: 2, payload: { note: "synced" } });
  await flushMicrotasks();

  const afterEnv = mock.sent.slice(5);
  assert.ok(afterEnv.length >= 1);
  assert.ok(
    afterEnv.some(
      (msg) =>
        msg.type === "ui.patch" &&
        msg.ops.some((op) => op.op === "text" && op.value === "Count:1:zh-CN"),
    ),
  );
  assert.ok(
    afterEnv.some(
      (msg) =>
        msg.type === "ui.patch" &&
        msg.ops.some((op) => op.op === "insert" && typeof op.node !== "string" && op.node.key === "notice"),
    ),
  );

  // ui.resync forces full ui.render
  const currentRev = mock.sent[mock.sent.length - 1]!.rev;
  mock.emit({ type: "ui.resync", viewId: "main", expectedRev: currentRev });
  const resyncMsg = mock.sent[mock.sent.length - 1]!;
  assert.equal(resyncMsg.type, "ui.render");
  assert.equal(resyncMsg.rev, currentRev + 1);

  // ui.closed unmounts cleanly
  assert.equal(cleanedUp, false);
  mock.emit({ type: "ui.closed", viewId: "main" });
  await flushMicrotasks();
  assert.equal(cleanedUp, true);
});

test("tags outside component whitelist fail TypeScript compilation", () => {
  const scratch = mkdtempSync(join(tmpdir(), "plugin-ui-tsc-"));
  const pkgRoot = process.env.PLUGIN_UI_PKG_ROOT ?? resolve(process.cwd(), "packages/plugin-ui");
  const tscScript = resolve(pkgRoot, "../../node_modules/typescript/bin/tsc");
  try {
    writeFileSync(
      join(scratch, "tsconfig.json"),
      JSON.stringify({
        compilerOptions: {
          target: "ES2022",
          module: "ESNext",
          moduleResolution: "Bundler",
          jsx: "react-jsx",
          jsxImportSource: "@cursor-byok/plugin-ui",
          strict: true,
          noEmit: true,
          skipLibCheck: true,
          paths: {
            "@cursor-byok/plugin-ui": [join(pkgRoot, "src/index.ts")],
            "@cursor-byok/plugin-ui/jsx-runtime": [join(pkgRoot, "src/jsx-runtime.ts")],
          },
        },
        include: ["bad.tsx"],
      }),
    );
    writeFileSync(
      join(scratch, "bad.tsx"),
      `export function Bad() { return <div>not allowed</div>; }\n`,
    );

    assert.throws(
      () => {
        execFileSync(process.execPath, [tscScript, "-p", join(scratch, "tsconfig.json")], {
          encoding: "utf8",
          stdio: "pipe",
        });
      },
      (err: unknown) => {
        const output = err as { stdout?: string; stderr?: string };
        return /div/.test(`${output.stdout ?? ""}\n${output.stderr ?? ""}`);
      },
    );
  } finally {
    rmSync(scratch, { recursive: true, force: true });
  }
});
