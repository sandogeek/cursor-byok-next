import assert from "node:assert/strict";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import test from "node:test";
import { execFileSync } from "node:child_process";
import { Component, Suspense, lazy, useEffect, useState, type ComponentType, type ReactNode } from "react";
import {
  Badge,
  Button,
  Field,
  Form,
  Input,
  List,
  ListItem,
  Stack,
  Text,
  createRoot,
  encodePathSegment,
  plugin,
  useHostParams,
  usePluginEvent,
  type HostParams,
  type JsonValue,
  type UiInboundMessage,
  type UiOutboundMessage,
  type ViewNode,
  type ViewTransport,
} from "../src/index.ts";
import { __setCoalescingForTest } from "../src/reconciler.ts";
import { applyPatch } from "../../../apps/desktop/src/ui/pluginViewProtocol.ts";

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
  // React's scheduler commits on later macrotasks, not within a single short
  // timer. A fixed 5ms wait was not enough under CI load (the initial render
  // had not been committed yet), which made these reconciler tests flaky.
  // Drain several event-loop turns, then settle once more with a 0ms timer.
  for (let turn = 0; turn < 8; turn += 1) {
    await new Promise<void>((resolvePromise) => setImmediate(resolvePromise));
  }
  await new Promise<void>((resolvePromise) => setTimeout(resolvePromise, 0));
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
    handlerId: incHandlerId,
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
    handlerId: inputChangeId,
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
    handlerId: reorderBtn.events!.onPress!,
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
    handlerId: trimBtn.events!.onPress!,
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

test("lossless key escaping, moves across slots/parents, unkeyed reorder, and duplicate keys", async () => {
  __setCoalescingForTest(false);
  const mock = createMockTransport();
  const root = createRoot("main", mock.transport);
  let hostTree: ViewNode | null = null;

  function applyNextFrames(fromIndex: number): void {
    for (const msg of mock.sent.slice(fromIndex)) {
      if (msg.type === "ui.render") {
        hostTree = structuredClone(msg.tree);
      } else if (msg.type === "ui.patch") {
        assert.ok(hostTree);
        hostTree = applyPatch(hostTree, msg.ops);
      }
    }
  }

  function MoveView() {
    const [phase, setPhase] = useState(0);
    const [items, setItems] = useState<string[]>(["a/b", "a_b", "a%2Fb", "0"]);
    const [unkeyedFlipped, setUnkeyedFlipped] = useState(false);

    return (
      <Stack key="wrap">
        <Button
          key="step1"
          label="Step1"
          onPress={() => {
            setItems(["0", "a/b", "a_b", "new/1"]);
            setPhase(1);
          }}
        />
        <Button
          key="step2"
          label="Step2"
          onPress={() => {
            setUnkeyedFlipped(true);
            setPhase(2);
          }}
        />
        <Stack key="source">
          {items.map((id) => (
            <Button key={id} label={`${id}:p${phase}`} />
          ))}
          {phase === 0 ? <Badge key="cross" label="moving" /> : null}
        </Stack>
        <Stack key="dest">
          {phase >= 1 ? <Badge key="cross" label="moved-cross" /> : null}
        </Stack>
        <Stack key="unkeyed">
          {unkeyedFlipped
            ? [<Text>second</Text>, <Text>first</Text>]
            : [<Text>first</Text>, <Text>second</Text>]}
        </Stack>
      </Stack>
    );
  }

  root.render(<MoveView />);
  await flushMicrotasks();
  applyNextFrames(0);
  assert.ok(hostTree);

  const wrap = hostTree!.children![0] as ViewNode;
  const step1Btn = wrap.children![0] as ViewNode;
  const step1Path = `root/${encodePathSegment("wrap")}/${encodePathSegment("step1")}`;

  let sentCursor = mock.sent.length;
  mock.emit({
    type: "ui.event",
    viewId: "main",
    rev: 1,
    nodeId: step1Path,
    handlerId: step1Btn.events!.onPress!,
    data: {},
  });
  await flushMicrotasks();
  applyNextFrames(sentCursor);

  const wrapAfter1 = hostTree!.children![0] as ViewNode;
  const sourceAfter1 = wrapAfter1.children![2] as ViewNode;
  assert.deepEqual(
    (sourceAfter1.children as ViewNode[]).map((c) => c.key),
    ["0", "a/b", "a_b", "new/1"],
  );
  assert.deepEqual(
    (sourceAfter1.children as ViewNode[]).map((c) => c.props?.label),
    ["0:p1", "a/b:p1", "a_b:p1", "new/1:p1"],
  );
  const destAfter1 = wrapAfter1.children![3] as ViewNode;
  assert.equal((destAfter1.children![0] as ViewNode).key, "cross");

  // Unkeyed reorder
  const step2Btn = wrapAfter1.children![1] as ViewNode;
  sentCursor = mock.sent.length;
  mock.emit({
    type: "ui.event",
    viewId: "main",
    rev: mock.sent[mock.sent.length - 1]!.rev,
    nodeId: "root/wrap/step2",
    handlerId: step2Btn.events!.onPress!,
    data: {},
  });
  await flushMicrotasks();
  applyNextFrames(sentCursor);

  const unkeyedBox = (hostTree!.children![0] as ViewNode).children![4] as ViewNode;
  assert.deepEqual(
    (unkeyedBox.children as ViewNode[]).map((c) => c.children?.[0]),
    ["second", "first"],
  );
  root.unmount();
  await flushMicrotasks();

  // Duplicate sibling keys must fail before sending an ambiguous tree
  const dupMock = createMockTransport();
  const dupRoot = createRoot("main", dupMock.transport);
  dupRoot.render(
    <Stack>
      <Text key="dup">one</Text>
      <Text key="dup">two</Text>
    </Stack>,
  );
  await flushMicrotasks();
  assert.equal(dupMock.sent.length, 0);
  dupRoot.unmount();
});

test("handleUiEvent enforces rev, nodeId, and bound handlerId; aborted renders do not mutate handlers", async () => {
  __setCoalescingForTest(false);
  const mock = createMockTransport();
  const root = createRoot("main", mock.transport);
  const calls: string[] = [];

  class Boundary extends Component<{ children: ReactNode }, { failed: boolean }> {
    override state = { failed: false };
    static getDerivedStateFromError() {
      return { failed: true };
    }
    override render() {
      if (this.state.failed) return <Text key="err">fallback</Text>;
      return this.props.children;
    }
  }

  function Bomb({ shouldThrow }: { shouldThrow: boolean }) {
    if (shouldThrow) throw new Error("aborted render");
    return <Text key="ok">ok</Text>;
  }

  let triggerVersion: ((v: number) => void) | null = null;
  let triggerPropFreeClosure: (() => void) | null = null;
  let triggerRemoveHandler: (() => void) | null = null;

  function HarnessView() {
    const [ver, setVer] = useState(1);
    const [closureTag, setClosureTag] = useState("c1");
    const [hasPress, setHasPress] = useState(true);
    triggerVersion = setVer;
    triggerPropFreeClosure = () => setClosureTag("c2");
    triggerRemoveHandler = () => setHasPress(false);

    return (
      <Boundary>
        <Stack key="box">
          <Button
            key="primary"
            label={ver === 2 ? "v2" : "v1"}
            onPress={hasPress ? () => calls.push(`primary:${ver}:${closureTag}`) : undefined}
          />
          <Button
            key="other"
            label="Other"
            onPress={() => calls.push("other")}
          />
          <Bomb shouldThrow={ver === 2} />
        </Stack>
      </Boundary>
    );
  }

  root.render(<HarnessView />);
  await flushMicrotasks();

  const initial = mock.sent[0]!;
  assert.equal(initial.type, "ui.render");
  const box = initial.tree.children![0] as ViewNode;
  const primary = box.children![0] as ViewNode;
  const other = box.children![1] as ViewNode;
  const primaryId = primary.events!.onPress!;
  const otherId = other.events!.onPress!;

  // In-sync with a missing path, a handler bound to another node, and a future rev are
  // all dropped; a trailing rev with an unbound handler is dropped as well.
  mock.emit({ type: "ui.event", viewId: "main", rev: 1, nodeId: "root/box/missing", handlerId: primaryId, data: {} });
  mock.emit({ type: "ui.event", viewId: "main", rev: 1, nodeId: "root/box/primary", handlerId: otherId, data: {} });
  mock.emit({ type: "ui.event", viewId: "main", rev: 99, nodeId: "root/box/primary", handlerId: primaryId, data: {} });
  mock.emit({ type: "ui.event", viewId: "main", rev: 0, nodeId: "root/box/primary", handlerId: "h_unbound", data: {} });
  assert.deepEqual(calls, []);

  // Valid event runs initial closure
  mock.emit({ type: "ui.event", viewId: "main", rev: 1, nodeId: "root/box/primary", handlerId: primaryId, data: {} });
  assert.deepEqual(calls, ["primary:1:c1"]);

  // A host `rev` behind the VM's is authorized by the handler binding alone: the host
  // has not polled the latest patch yet, so its path may already be stale.
  mock.emit({ type: "ui.event", viewId: "main", rev: 0, nodeId: "root/box/stale", handlerId: primaryId, data: {} });
  assert.deepEqual(calls, ["primary:1:c1", "primary:1:c1"]);

  // Unbound or unknown handler IDs stay dropped even when the path is stale
  mock.emit({ type: "ui.event", viewId: "main", rev: 0, nodeId: "root/box/primary", handlerId: "h_unknown", data: {} });
  assert.deepEqual(calls, ["primary:1:c1", "primary:1:c1"]);

  // Prop-free closure change updates handler at commit without emitting a redundant patch
  const sentBeforeClosure = mock.sent.length;
  triggerPropFreeClosure!();
  await flushMicrotasks();
  assert.equal(mock.sent.length, sentBeforeClosure);
  mock.emit({ type: "ui.event", viewId: "main", rev: 1, nodeId: "root/box/primary", handlerId: primaryId, data: {} });
  assert.deepEqual(calls, ["primary:1:c1", "primary:1:c1", "primary:1:c2"]);

  // Remove event handler cleans up entry so old handlerId no longer fires
  triggerRemoveHandler!();
  await flushMicrotasks();
  const revAfterRemove = mock.sent[mock.sent.length - 1]!.rev;
  mock.emit({ type: "ui.event", viewId: "main", rev: revAfterRemove, nodeId: "root/box/primary", handlerId: primaryId, data: {} });
  assert.deepEqual(calls, ["primary:1:c1", "primary:1:c1", "primary:1:c2"]);

  // Render-phase abort (ErrorBoundary catches Bomb) does not invoke aborted button handler
  triggerVersion!(2);
  await flushMicrotasks();
  const revAfterError = mock.sent[mock.sent.length - 1]!.rev;
  mock.emit({ type: "ui.event", viewId: "main", rev: revAfterError, nodeId: "root/box/primary", handlerId: primaryId, data: {} });
  assert.deepEqual(calls, ["primary:1:c1", "primary:1:c1", "primary:1:c2"]);

  root.unmount();
  await flushMicrotasks();
});

test("shared protocol-cases fixtures match TSX applyPatch and benchmark 2000 nodes + 500 ops", () => {
  const pkgRoot = process.env.PLUGIN_UI_PKG_ROOT ?? resolve(process.cwd(), "packages/plugin-ui");
  const raw = readFileSync(join(pkgRoot, "test/fixtures/protocol-cases.json"), "utf8");
  const fixtures = JSON.parse(raw) as {
    patchConsistencyCases: Array<{ name: string; initial: ViewNode; ops: any[]; expected: ViewNode }>;
    invalidPatches: Array<{ name: string; initial: ViewNode; ops: any[] }>;
  };

  for (const c of fixtures.patchConsistencyCases) {
    const out = applyPatch(c.initial, c.ops);
    assert.deepEqual(out, c.expected, `patchConsistencyCase failed: ${c.name}`);
  }
  for (const c of fixtures.invalidPatches) {
    assert.throws(() => applyPatch(c.initial, c.ops), `invalidPatch should throw: ${c.name}`);
  }

  // Max-scale benchmark: 2000 nodes + 500 ops
  const largeTree: ViewNode = {
    type: "Stack",
    children: Array.from({ length: 1999 }, (_, i) => ({
      type: "Text",
      key: `k${i}`,
      props: { variant: "body" },
    })),
  };
  const ops = Array.from({ length: 500 }, (_, i) => ({
    op: "update" as const,
    path: `root/k${i}`,
    props: { tone: "success" },
  }));
  const t0 = performance.now();
  const next = applyPatch(largeTree, ops);
  const dt = performance.now() - t0;
  assert.equal((next.children![499] as ViewNode).props?.tone, "success");
  assert.ok(dt < 500, `applyPatch 2000 nodes + 500 ops took too long: ${dt}ms`);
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

    writeFileSync(
      join(scratch, "bad.tsx"),
      `import { Badge, Text } from "@cursor-byok/plugin-ui";\nexport function BadText() { return <Text>hello <Badge label="x" /></Text>; }\n`,
    );
    assert.throws(() => {
      execFileSync(process.execPath, [tscScript, "-p", join(scratch, "tsconfig.json")], {
        encoding: "utf8",
        stdio: "pipe",
      });
    });
  } finally {
    rmSync(scratch, { recursive: true, force: true });
  }
});

test("Text rejects component children at runtime in reconciler", async () => {
  __setCoalescingForTest(false);
  const mock = createMockTransport();
  const root = createRoot("main", mock.transport);
  const errors: unknown[] = [];

  class CatchBoundary extends Component<{ children: ReactNode }, { failed: boolean }> {
    override state = { failed: false };
    static getDerivedStateFromError() {
      return { failed: true };
    }
    override componentDidCatch(error: unknown) {
      errors.push(error);
    }
    override render() {
      if (this.state.failed) return <Text key="fallback">error</Text>;
      return this.props.children;
    }
  }

  const UnsafeText = Text as unknown as ComponentType<{ children?: ReactNode }>;
  root.render(
    <CatchBoundary>
      <UnsafeText>
        prefix <Badge label="nested" />
      </UnsafeText>
    </CatchBoundary>,
  );
  await flushMicrotasks();
  assert.ok(errors.some((e) => e instanceof Error && /Text node cannot contain component children/.test(e.message)));
  root.unmount();
  await flushMicrotasks();
});

test("lifecycle state machine: duplicate-key resync recovery, coalescing, flush, and closed guards", async () => {
  // 1. Pre-initial ui.event (rev 0) is dropped, and post-initial duplicate key recovers via ui.render
  __setCoalescingForTest(false);
  const dupMock = createMockTransport();
  const dupRoot = createRoot("main", dupMock.transport);
  let earlyCalls = 0;

  // Before initial render, rev=0 event must not invoke anything
  dupMock.emit({ type: "ui.event", viewId: "main", rev: 0, nodeId: "root", handlerId: "h_1", data: {} });
  assert.equal(dupMock.sent.length, 0);

  let setMode!: (mode: "valid" | "dup" | "fixed") => void;
  function DupRecoveryView() {
    const [mode, updateMode] = useState<"valid" | "dup" | "fixed">("valid");
    setMode = updateMode;
    return (
      <Stack key="box">
        <Button key="btn" label="Go" onPress={() => { earlyCalls += 1; }} />
        {mode === "dup" ? [<Text key="same">a</Text>, <Text key="same">b</Text>] : <Text key="ok">{mode}</Text>}
      </Stack>
    );
  }

  dupRoot.render(<DupRecoveryView />);
  await flushMicrotasks();
  assert.equal(dupMock.sent.length, 1);
  assert.equal(dupMock.sent[0]!.type, "ui.render");
  assert.equal(dupMock.sent[0]!.rev, 1);

  // Trigger duplicate sibling keys after initial render -> nothing sent, state moves to resyncing
  setMode("dup");
  await flushMicrotasks();
  assert.equal(dupMock.sent.length, 1);

  // Fixing duplicate keys must emit a full ui.render (rev 2), not a broken ui.patch
  setMode("fixed");
  await flushMicrotasks();
  assert.equal(dupMock.sent.length, 2);
  const recovered = dupMock.sent[1]!;
  assert.equal(recovered.type, "ui.render");
  assert.equal(recovered.rev, 2);

  // 2. Coalescing: initial render flushes immediately; rapid updates coalesce into one patch
  __setCoalescingForTest(true);
  try {
    const coalMock = createMockTransport();
    const coalRoot = createRoot("main", coalMock.transport);
    let setVal!: (v: number) => void;
    let pressCount = 0;

    function CoalesceView() {
      const [val, updateVal] = useState(0);
      setVal = updateVal;
      return (
        <Stack key="box">
          <Text key="lbl">{`v:${val}`}</Text>
          <Button key="btn" label="Tap" onPress={() => { pressCount += 1; }} />
        </Stack>
      );
    }

    const flushSoon = () => new Promise<void>((r) => setTimeout(r, 1));

    coalRoot.render(<CoalesceView />);
    await flushMicrotasks();
    assert.equal(coalMock.sent.length, 1);
    assert.equal(coalMock.sent[0]!.type, "ui.render");

    // Advance past 16ms so setVal(1) resets lastSentAtMs cleanly right before rapid updates
    await new Promise((r) => setTimeout(r, 25));
    setVal(1);
    await flushSoon();
    assert.equal(coalMock.sent.length, 2);
    assert.equal(coalMock.sent[1]!.type, "ui.patch");

    // Rapid updates within the 16ms window stay buffered until timer fires
    setVal(2);
    await flushSoon();
    setVal(3);
    await flushSoon();
    assert.equal(coalMock.sent.length, 2);

    await new Promise((r) => setTimeout(r, 30));
    assert.equal(coalMock.sent.length, 3);
    assert.equal(coalMock.sent[2]!.type, "ui.patch");
    assert.equal(coalMock.sent[2]!.rev, 3);

    // Manual flush() cancels pending coalescing timer and emits immediately.
    // Wait a full coalescing window first: the flush above fired at ~16ms into
    // the previous wait, so `elapsed` since that send can still be < 16ms here
    // and the update would be buffered instead of sent eagerly. That race is
    // exactly what made this case flake under CI load.
    await new Promise((r) => setTimeout(r, 25));
    setVal(4);
    await flushSoon();
    assert.equal(coalMock.sent.length, 4); // elapsed >= 16ms, flushes immediately and resets window
    setVal(5);
    await flushSoon();
    assert.equal(coalMock.sent.length, 4); // buffered within 16ms window
    coalRoot.flush();
    assert.equal(coalMock.sent.length, 5);
    assert.equal(coalMock.sent[4]!.type, "ui.patch");
    assert.equal(coalMock.sent[4]!.rev, 5);
    await new Promise((r) => setTimeout(r, 30));
    assert.equal(coalMock.sent.length, 5);

    // ui.resync cancels pending coalescing timer and immediately emits ui.render
    setVal(6);
    await flushSoon();
    assert.equal(coalMock.sent.length, 6); // elapsed >= 16ms, flushes immediately and resets window
    setVal(7);
    await flushSoon();
    assert.equal(coalMock.sent.length, 6); // buffered within 16ms window
    coalMock.emit({ type: "ui.resync", viewId: "main", expectedRev: 10 });
    assert.equal(coalMock.sent.length, 7);
    const resyncFrame = coalMock.sent[6]!;
    assert.equal(resyncFrame.type, "ui.render");
    assert.equal(resyncFrame.rev, 11);
    await new Promise((r) => setTimeout(r, 30));
    assert.equal(coalMock.sent.length, 7);

    // unmount() cancels pending coalescing timer and ignores later resync/event/flush/render
    setVal(8);
    await flushSoon();
    assert.equal(coalMock.sent.length, 8); // elapsed >= 16ms, flushes immediately and resets window
    setVal(9);
    await flushSoon();
    assert.equal(coalMock.sent.length, 8); // buffered within 16ms window

    // A host `rev` that trails the VM is authorized by the handler binding alone
    const box = resyncFrame.tree.children![0] as ViewNode;
    const btn = box.children![1] as ViewNode;
    coalMock.emit({
      type: "ui.event",
      viewId: "main",
      rev: 10,
      nodeId: "root/box/before-resync",
      handlerId: btn.events!.onPress!,
      data: {},
    });
    assert.equal(pressCount, 1);

    coalRoot.unmount();
    coalMock.emit({
      type: "ui.event",
      viewId: "main",
      rev: 11,
      nodeId: "root/box/btn",
      handlerId: btn.events!.onPress!,
      data: {},
    });
    assert.equal(pressCount, 1);
    coalMock.emit({ type: "ui.resync", viewId: "main", expectedRev: 20 });
    coalRoot.flush();
    coalRoot.render(<CoalesceView />);
    await new Promise((r) => setTimeout(r, 30));
    assert.equal(coalMock.sent.length, 8);
    assert.equal(pressCount, 1);
  } finally {
    __setCoalescingForTest(false);
    dupRoot.unmount();
  }
  assert.equal(earlyCalls, 0);
});

test("Suspense visibility never leaks a hidden prop into the wire tree or later updates", async () => {
  __setCoalescingForTest(false);
  const mock = createMockTransport();
  const root = createRoot("main", mock.transport);
  let hostTree: ViewNode | null = null;

  function applyFrames(fromIndex: number): void {
    for (const msg of mock.sent.slice(fromIndex)) {
      if (msg.type === "ui.render") {
        hostTree = structuredClone(msg.tree);
      } else if (msg.type === "ui.patch") {
        assert.ok(hostTree);
        hostTree = applyPatch(hostTree, msg.ops);
      }
    }
  }

  function hasHiddenProp(node: ViewNode | { children?: unknown[] }): boolean {
    const record = node as { props?: Record<string, unknown>; children?: unknown[] };
    if (record.props && "hidden" in record.props) return true;
    return (record.children ?? []).some((child) => typeof child === "object" && child !== null && hasHiddenProp(child as ViewNode));
  }

  let resolveGate: () => void = () => {};
  const gate = new Promise<void>((r) => {
    resolveGate = r;
  });
  let resolved = false;

  function Slow() {
    if (!resolved) throw gate.then(() => { resolved = true; });
    return <Button key="inner" label="ready" onPress={() => {}} />;
  }

  function SuspenseView() {
    const [show, setShow] = useState(false);
    return (
      <Stack key="box">
        <Button key="trigger" label="show" onPress={() => setShow(true)} />
        <Suspense fallback={<Text key="fb">loading</Text>}>{show ? <Slow /> : null}</Suspense>
      </Stack>
    );
  }

  root.render(<SuspenseView />);
  await flushMicrotasks();
  applyFrames(0);
  assert.ok(hostTree);

  let sentCursor = mock.sent.length;
  mock.emit({
    type: "ui.event",
    viewId: "main",
    rev: mock.sent[mock.sent.length - 1]!.rev,
    nodeId: "root/box/trigger",
    handlerId: ((hostTree as ViewNode).children![0] as ViewNode).children![0]!.events!.onPress!,
    data: {},
  });
  await flushMicrotasks();
  applyFrames(sentCursor);
  assert.equal(hasHiddenProp(hostTree!), false, "suspended fallback must not carry hidden");

  resolveGate();
  await flushMicrotasks();
  await flushMicrotasks();
  sentCursor = mock.sent.length;
  await flushMicrotasks();
  applyFrames(sentCursor);
  assert.ok(hostTree);
  assert.equal(hasHiddenProp(hostTree!), false, "resolved content must not carry hidden");

  for (const msg of mock.sent) {
    if (msg.type === "ui.render") {
      assert.equal(hasHiddenProp(msg.tree), false, "ui.render must not serialize hidden");
    } else if (msg.type === "ui.patch") {
      for (const op of msg.ops) {
        assert.equal(
          op.op === "update" && op.props !== undefined && "hidden" in op.props,
          false,
          "ui.patch must not send hidden",
        );
      }
    }
  }

  root.unmount();
  await flushMicrotasks();
});
