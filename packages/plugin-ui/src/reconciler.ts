/// <reference path="./vm-globals.d.ts" />
import type { ReactNode } from "react";
import ReactReconciler from "react-reconciler";
import { ConcurrentRoot } from "react-reconciler/constants.js";
import {
  __notifyHostInbound,
  __setActiveParams,
  __setDefaultTransport,
  createGlobalTransport,
  type ViewTransport,
} from "./bridge.ts";
import {
  decodePathSegment,
  encodePathSegment,
  MAX_PATCH_OPS,
  NODE_TYPE_SET,
  type HandlerId,
  type JsonValue,
  type NodeType,
  type PatchOp,
  type UiEventMessage,
  type ViewNode,
} from "./protocol.ts";

const MAX_PATCH_OPS_PER_BATCH = MAX_PATCH_OPS;
const FRAME_COALESCE_MS = 16;
const ALL_DIGITS_RE = /^\d+$/;

interface ShadowNode {
  kind: "node";
  type: NodeType;
  userKey?: string;
  props: Record<string, JsonValue>;
  /** Host event name -> handler ID, serialized into `ui.render` / `ui.patch`. */
  events: Record<string, HandlerId>;
  /** Host event name -> handler ID for the currently mounted closure set. */
  eventIds: Record<string, HandlerId>;
  /** Host event name -> the live closure kept on this side of the VM. */
  eventFns: Record<string, (data: unknown) => void>;
  children: Array<ShadowNode | ShadowText>;
  parent: ShadowNode | null;
}

interface ShadowText {
  kind: "text";
  text: string;
  parent: ShadowNode | null;
}

type TimedFlushState = {
  rev: number;
  lastSentAtMs: number;
  flushTimer: ReturnType<typeof setTimeout> | null;
};

type LifecycleState =
  | {
      kind: "initial";
      revFloor: number;
    }
  | ({
      kind: "synced";
      pendingOps: PatchOp[];
    } & TimedFlushState)
  | ({
      kind: "resyncing";
    } & TimedFlushState)
  | {
      kind: "closed";
    };

interface RootContainer {
  viewId: string;
  root: ShadowNode;
  transport: ViewTransport;
  handlers: Map<string, (data: unknown) => void>;
  nextHandlerSeq: number;
  state: LifecycleState;
}

type RawProps = Record<string, unknown>;

const EVENT_NAMES = new Set(["onPress", "onChange", "onSubmit"]);

function sanitizeJsonValue(value: unknown): JsonValue | undefined {
  if (value === null) return null;
  if (typeof value === "string" || typeof value === "boolean") return value;
  if (typeof value === "number") return Number.isFinite(value) ? value : undefined;
  if (Array.isArray(value)) {
    const out: JsonValue[] = [];
    for (const item of value) {
      const sanitized = sanitizeJsonValue(item);
      if (sanitized !== undefined) out.push(sanitized);
    }
    return out;
  }
  if (typeof value === "object") {
    const out: Record<string, JsonValue> = {};
    for (const [k, v] of Object.entries(value as Record<string, unknown>)) {
      if (typeof v === "function" || v === undefined) continue;
      const sanitized = sanitizeJsonValue(v);
      if (sanitized !== undefined) out[k] = sanitized;
    }
    return out;
  }
  return undefined;
}

function jsonEqual(a: unknown, b: unknown): boolean {
  if (Object.is(a, b)) return true;
  if (typeof a !== typeof b || a === null || b === null) return false;
  if (typeof a !== "object") return false;
  if (Array.isArray(a) || Array.isArray(b)) {
    if (!Array.isArray(a) || !Array.isArray(b) || a.length !== b.length) return false;
    for (let i = 0; i < a.length; i += 1) {
      if (!jsonEqual(a[i], b[i])) return false;
    }
    return true;
  }
  const ao = a as Record<string, unknown>;
  const bo = b as Record<string, unknown>;
  const ak = Object.keys(ao);
  const bk = Object.keys(bo);
  if (ak.length !== bk.length) return false;
  for (const key of ak) {
    if (!Object.hasOwn(bo, key) || !jsonEqual(ao[key], bo[key])) return false;
  }
  return true;
}

function normalizeUserKey(raw: string | null | undefined): string | undefined {
  if (typeof raw !== "string" || raw.length === 0) return undefined;
  return raw;
}

function extractPropsAndEvents(rawProps: RawProps): {
  props: Record<string, JsonValue>;
  eventFns: Record<string, (data: unknown) => void>;
} {
  const props: Record<string, JsonValue> = {};
  const eventFns: Record<string, (data: unknown) => void> = {};

  for (const [key, value] of Object.entries(rawProps)) {
    if (key === "children" || key === "key" || key === "ref") continue;
    if (EVENT_NAMES.has(key) && typeof value === "function") {
      eventFns[key] = value as (data: unknown) => void;
      continue;
    }
    if (typeof value === "function" || value === undefined) continue;
    const json = sanitizeJsonValue(value);
    if (json !== undefined) {
      props[key] = json;
    }
  }

  return { props, eventFns };
}

function eventFnsEqual(
  a: Record<string, (data: unknown) => void>,
  b: Record<string, (data: unknown) => void>,
): boolean {
  const ak = Object.keys(a);
  const bk = Object.keys(b);
  if (ak.length !== bk.length) return false;
  for (const key of ak) {
    if (!Object.hasOwn(b, key) || a[key] !== b[key]) return false;
  }
  return true;
}

/**
 * Binds the host event names in `nextEventFns` to stable handler IDs.
 *
 * `eventName` (e.g. `onPress`) is the protocol slot the host renders; the value stored
 * in `node.events` and `container.handlers` is a handler ID the host dispatches back
 * verbatim in `ui.event.handlerId`.
 */
function syncNodeHandlers(
  node: ShadowNode,
  container: RootContainer,
  nextEventFns: Record<string, (data: unknown) => void>,
): void {
  const nextEvents: Record<string, HandlerId> = {};
  const nextEventIds: Record<string, HandlerId> = {};

  for (const [eventName, fn] of Object.entries(nextEventFns)) {
    let handlerId = node.eventIds[eventName];
    if (!handlerId) {
      container.nextHandlerSeq += 1;
      handlerId = `h_${container.nextHandlerSeq}`;
    }
    container.handlers.set(handlerId, fn);
    nextEventIds[eventName] = handlerId;
    nextEvents[eventName] = handlerId;
  }

  for (const [eventName, oldId] of Object.entries(node.eventIds)) {
    if (!Object.hasOwn(nextEventFns, eventName)) {
      container.handlers.delete(oldId);
    }
  }

  node.eventFns = nextEventFns;
  node.eventIds = nextEventIds;
  node.events = nextEvents;
}

function activateSubtreeHandlers(node: ShadowNode | ShadowText, container: RootContainer): void {
  if (node.kind === "text") return;
  syncNodeHandlers(node, container, node.eventFns);
  for (const child of node.children) {
    activateSubtreeHandlers(child, container);
  }
}

function unregisterHandlers(node: ShadowNode | ShadowText, container: RootContainer): void {
  if (node.kind === "text") return;
  for (const handlerId of Object.values(node.eventIds)) {
    container.handlers.delete(handlerId);
  }
  node.eventIds = {};
  node.events = {};
  for (const child of node.children) {
    unregisterHandlers(child, container);
  }
}

function isConnectedToRoot(node: ShadowNode | ShadowText, root: ShadowNode): boolean {
  let cursor: ShadowNode | ShadowText | null = node;
  while (cursor) {
    if (cursor === root) return true;
    cursor = cursor.parent;
  }
  return false;
}

function pathOf(node: ShadowNode | ShadowText, root: ShadowNode): string {
  if (node === root) return "root";
  const segments: string[] = [];
  let cursor: ShadowNode | ShadowText | null = node;
  while (cursor && cursor !== root) {
    const parent: ShadowNode | null = cursor.parent;
    if (!parent) {
      throw new Error("cannot compute path of detached node");
    }
    if (cursor.kind === "node" && cursor.userKey !== undefined) {
      segments.push(encodePathSegment(cursor.userKey));
    } else {
      const index = parent.children.indexOf(cursor);
      if (index < 0) {
        throw new Error("shadow child missing from parent children");
      }
      segments.push(String(index));
    }
    cursor = parent;
  }
  segments.reverse();
  return `root/${segments.join("/")}`;
}

function resolveShadowNode(root: ShadowNode, path: string): ShadowNode | ShadowText | null {
  if (path === "root") return root;
  if (!path.startsWith("root/")) return null;
  const segments = path.slice("root/".length).split("/");
  let cursor: ShadowNode | ShadowText = root;
  for (const seg of segments) {
    if (cursor.kind !== "node") return null;
    if (ALL_DIGITS_RE.test(seg)) {
      const idx = Number.parseInt(seg, 10);
      const child: ShadowNode | ShadowText | undefined = cursor.children[idx];
      if (!child || (child.kind === "node" && child.userKey !== undefined)) {
        return null;
      }
      cursor = child;
    } else {
      const decoded = decodePathSegment(seg);
      if (decoded === null) return null;
      const found: ShadowNode | ShadowText | undefined = cursor.children.find(
        (child) => child.kind === "node" && child.userKey === decoded,
      );
      if (!found) return null;
      cursor = found;
    }
  }
  return cursor;
}

function findDuplicateSiblingKey(node: ShadowNode, root: ShadowNode): string | null {
  const seen = new Set<string>();
  for (const child of node.children) {
    if (child.kind !== "node") continue;
    if (child.userKey !== undefined) {
      if (seen.has(child.userKey)) {
        return `Duplicate sibling key "${child.userKey}" under ${pathOf(node, root)}`;
      }
      seen.add(child.userKey);
    }
    const nested = findDuplicateSiblingKey(child, root);
    if (nested !== null) return nested;
  }
  return null;
}

function serializeNode(node: ShadowNode): ViewNode {
  const out: ViewNode = { type: node.type };
  if (node.userKey !== undefined) out.key = node.userKey;
  if (Object.keys(node.props).length > 0) out.props = { ...node.props };
  if (Object.keys(node.events).length > 0) out.events = { ...node.events };
  if (node.children.length > 0) {
    out.children = node.children.map((child) =>
      child.kind === "text" ? child.text : serializeNode(child),
    );
  }
  return out;
}

function serializeChild(child: ShadowNode | ShadowText): ViewNode | string {
  return child.kind === "text" ? child.text : serializeNode(child);
}

function clearFlushTimer(state: LifecycleState): void {
  if ((state.kind === "synced" || state.kind === "resyncing") && state.flushTimer !== null) {
    clearTimeout(state.flushTimer);
    state.flushTimer = null;
  }
}

function hasRenderedTree(state: LifecycleState): boolean {
  return state.kind === "synced" || state.kind === "resyncing";
}

function sendFullRender(container: RootContainer, rev: number): void {
  container.state = {
    kind: "synced",
    rev,
    pendingOps: [],
    lastSentAtMs: Date.now(),
    flushTimer: null,
  };
  container.transport.sendUi({
    type: "ui.render",
    version: 1,
    viewId: container.viewId,
    rev,
    tree: serializeNode(container.root),
  });
}

function requestResync(container: RootContainer, expectedRev: number): void {
  const state = container.state;
  if (state.kind === "closed") return;
  if (state.kind === "initial") {
    state.revFloor = Math.max(state.revFloor, expectedRev);
    emitFlush(container);
    return;
  }
  clearFlushTimer(state);
  container.state = {
    kind: "resyncing",
    rev: Math.max(state.rev, expectedRev),
    lastSentAtMs: state.lastSentAtMs,
    flushTimer: null,
  };
  emitFlush(container);
}

function emitFlush(container: RootContainer): void {
  const state = container.state;
  if (state.kind === "closed") return;
  clearFlushTimer(state);

  const dupError = findDuplicateSiblingKey(container.root, container.root);
  if (dupError !== null) {
    if (state.kind === "synced") {
      container.state = {
        kind: "resyncing",
        rev: state.rev,
        lastSentAtMs: state.lastSentAtMs,
        flushTimer: null,
      };
    }
    if (typeof console !== "undefined" && typeof console.error === "function") {
      console.error(`[plugin-ui] ${dupError}`);
    }
    return;
  }

  if (state.kind === "initial") {
    sendFullRender(container, state.revFloor + 1);
    return;
  }

  if (state.kind === "resyncing" || state.pendingOps.length > MAX_PATCH_OPS_PER_BATCH) {
    sendFullRender(container, state.rev + 1);
    return;
  }

  if (state.pendingOps.length === 0) return;

  const baseRev = state.rev;
  const nextRev = baseRev + 1;
  const ops = state.pendingOps;
  state.rev = nextRev;
  state.pendingOps = [];
  state.lastSentAtMs = Date.now();
  container.transport.sendUi({
    type: "ui.patch",
    version: 1,
    viewId: container.viewId,
    rev: nextRev,
    baseRev,
    ops,
  });
}

function scheduleFlush(container: RootContainer, immediate: boolean): void {
  const state = container.state;
  if (state.kind === "closed") return;
  if (state.kind === "initial") {
    emitFlush(container);
    return;
  }
  if (state.kind === "synced" && state.pendingOps.length === 0) {
    return;
  }
  if (immediate) {
    emitFlush(container);
    return;
  }
  const elapsed = Date.now() - state.lastSentAtMs;
  if (elapsed >= FRAME_COALESCE_MS) {
    emitFlush(container);
    return;
  }
  if (state.flushTimer === null) {
    state.flushTimer = setTimeout(() => {
      if (container.state.kind !== "synced" && container.state.kind !== "resyncing") {
        return;
      }
      container.state.flushTimer = null;
      emitFlush(container);
    }, Math.max(1, FRAME_COALESCE_MS - elapsed));
  }
}

function assertValidChildForParent(parent: ShadowNode, child: ShadowNode | ShadowText): void {
  if (parent.type === "Text" && child.kind === "node") {
    throw new Error("Text node cannot contain component children");
  }
}

function removeFromParent(child: ShadowNode | ShadowText): void {
  const parent = child.parent;
  if (!parent) return;
  const idx = parent.children.indexOf(child);
  if (idx >= 0) {
    parent.children.splice(idx, 1);
  }
  child.parent = null;
}

function insertChildNode(
  container: RootContainer,
  parent: ShadowNode,
  child: ShadowNode | ShadowText,
  beforeChild?: ShadowNode | ShadowText,
): void {
  assertValidChildForParent(parent, child);
  const isMove = child.parent !== null;
  if (isMove) {
    const fromConnected = isConnectedToRoot(child, container.root);
    const rendered = hasRenderedTree(container.state);
    const oldPath = fromConnected && rendered ? pathOf(child, container.root) : null;
    if (
      rendered &&
      fromConnected &&
      child.kind === "node" &&
      child.userKey === undefined &&
      typeof console !== "undefined" &&
      typeof console.warn === "function"
    ) {
      console.warn(
        `[plugin-ui] Moving unkeyed ${child.type} node at ${oldPath ?? "detached"}; add a unique key prop to list items.`,
      );
    }
    removeFromParent(child);
    const toIndex = beforeChild ? parent.children.indexOf(beforeChild) : parent.children.length;
    const clampedIndex = toIndex < 0 ? parent.children.length : toIndex;
    parent.children.splice(clampedIndex, 0, child);
    child.parent = parent;
    const toConnected = isConnectedToRoot(parent, container.root);
    if (toConnected) {
      if (!fromConnected) {
        activateSubtreeHandlers(child, container);
      }
      if (container.state.kind === "synced") {
        if (oldPath !== null) {
          container.state.pendingOps.push({
            op: "move",
            path: oldPath,
            toParentPath: pathOf(parent, container.root),
            toIndex: clampedIndex,
          });
        } else {
          container.state.pendingOps.push({
            op: "insert",
            parentPath: pathOf(parent, container.root),
            index: clampedIndex,
            node: serializeChild(child),
          });
        }
      }
    } else if (fromConnected) {
      unregisterHandlers(child, container);
      if (container.state.kind === "synced" && oldPath !== null) {
        container.state.pendingOps.push({ op: "remove", path: oldPath });
      }
    }
    return;
  }

  const index = beforeChild ? parent.children.indexOf(beforeChild) : parent.children.length;
  const clampedIndex = index < 0 ? parent.children.length : index;
  parent.children.splice(clampedIndex, 0, child);
  child.parent = parent;
  if (isConnectedToRoot(parent, container.root)) {
    activateSubtreeHandlers(child, container);
    if (container.state.kind === "synced") {
      container.state.pendingOps.push({
        op: "insert",
        parentPath: pathOf(parent, container.root),
        index: clampedIndex,
        node: serializeChild(child),
      });
    }
  }
}

function removeChildNode(
  container: RootContainer,
  parent: ShadowNode,
  child: ShadowNode | ShadowText,
): void {
  const path =
    container.state.kind === "synced" && isConnectedToRoot(child, container.root)
      ? pathOf(child, container.root)
      : null;
  removeFromParent(child);
  unregisterHandlers(child, container);
  if (path !== null && container.state.kind === "synced") {
    container.state.pendingOps.push({ op: "remove", path });
  }
}

type UpdatePayload = {
  props: Record<string, JsonValue>;
  eventFns: Record<string, (data: unknown) => void>;
};

let batchCoalesceEnabled = true;

export function __setCoalescingForTest(enabled: boolean): void {
  batchCoalesceEnabled = enabled;
}

const reconciler = ReactReconciler<
  NodeType,
  RawProps,
  RootContainer,
  ShadowNode,
  ShadowText,
  never,
  never,
  ShadowNode | ShadowText,
  RootContainer,
  UpdatePayload,
  never,
  ReturnType<typeof setTimeout>,
  number
>({
  supportsMutation: true,
  supportsPersistence: false,
  supportsHydration: false,
  isPrimaryRenderer: true,
  noTimeout: -1,

  createInstance(type, rawProps, _rootContainer, _hostContext, internalHandle) {
    if (!NODE_TYPE_SET.has(type)) {
      throw new Error(`Unsupported plugin UI element: ${String(type)}`);
    }
    const userKey = normalizeUserKey((internalHandle as { key?: string | null } | null)?.key);
    const { props, eventFns } = extractPropsAndEvents(rawProps);
    return {
      kind: "node",
      type,
      userKey,
      props,
      events: {},
      eventIds: {},
      eventFns,
      children: [],
      parent: null,
    };
  },

  createTextInstance(text) {
    return {
      kind: "text",
      text,
      parent: null,
    };
  },

  appendInitialChild(parent, child) {
    assertValidChildForParent(parent, child);
    parent.children.push(child);
    child.parent = parent;
  },

  finalizeInitialChildren() {
    return false;
  },

  prepareUpdate(instance, _type, _oldProps, newProps) {
    const next = extractPropsAndEvents(newProps);
    const propsChanged = !jsonEqual(instance.props, next.props);
    const eventFnsChanged = !eventFnsEqual(instance.eventFns, next.eventFns);
    if (!propsChanged && !eventFnsChanged) return null;
    return next;
  },

  shouldSetTextContent() {
    return false;
  },

  getRootHostContext(rootContainer) {
    return rootContainer;
  },

  getChildHostContext(parentHostContext) {
    return parentHostContext;
  },

  getPublicInstance(instance) {
    return instance;
  },

  prepareForCommit() {
    return null;
  },

  resetAfterCommit(rootContainer) {
    scheduleFlush(rootContainer, !batchCoalesceEnabled);
  },

  preparePortalMount() {},

  scheduleTimeout: setTimeout,
  cancelTimeout: clearTimeout,

  getCurrentEventPriority() {
    return 0b0000000000000000000000000010000; // DefaultEventPriority
  },

  getInstanceFromNode() {
    return null;
  },

  beforeActiveInstanceBlur() {},
  afterActiveInstanceBlur() {},
  prepareScopeUpdate() {},
  getInstanceFromScope() {
    return null;
  },
  detachDeletedInstance() {},

  appendChild(parent, child) {
    const container = findRootContainer(parent);
    if (container) {
      insertChildNode(container, parent, child);
    } else {
      assertValidChildForParent(parent, child);
      removeFromParent(child);
      parent.children.push(child);
      child.parent = parent;
    }
  },

  appendChildToContainer(container, child) {
    insertChildNode(container, container.root, child);
  },

  insertBefore(parent, child, beforeChild) {
    const container = findRootContainer(parent);
    if (container) {
      insertChildNode(container, parent, child, beforeChild);
    } else {
      assertValidChildForParent(parent, child);
      removeFromParent(child);
      const idx = parent.children.indexOf(beforeChild);
      parent.children.splice(idx < 0 ? parent.children.length : idx, 0, child);
      child.parent = parent;
    }
  },

  insertInContainerBefore(container, child, beforeChild) {
    insertChildNode(container, container.root, child, beforeChild);
  },

  removeChild(parent, child) {
    const container = findRootContainer(parent);
    if (container) {
      removeChildNode(container, parent, child);
    } else {
      removeFromParent(child);
    }
  },

  removeChildFromContainer(container, child) {
    removeChildNode(container, container.root, child);
  },

  commitUpdate(instance, updatePayload) {
    const container = findRootContainer(instance);
    const propsChanged = !jsonEqual(instance.props, updatePayload.props);
    const prevEvents = container?.state.kind === "synced" ? { ...instance.events } : null;
    instance.props = updatePayload.props;
    if (container && isConnectedToRoot(instance, container.root)) {
      syncNodeHandlers(instance, container, updatePayload.eventFns);
      if (container.state.kind === "synced" && prevEvents !== null) {
        const eventsChanged = !jsonEqual(prevEvents, instance.events);
        if (propsChanged || eventsChanged) {
          const op: PatchOp = {
            op: "update",
            path: pathOf(instance, container.root),
          };
          if (propsChanged) op.props = { ...instance.props };
          if (eventsChanged) op.events = { ...instance.events };
          container.state.pendingOps.push(op);
        }
      }
    } else {
      instance.eventFns = updatePayload.eventFns;
    }
  },

  commitTextUpdate(textInstance, _oldText, newText) {
    textInstance.text = newText;
    const container = findRootContainer(textInstance);
    if (
      container &&
      container.state.kind === "synced" &&
      isConnectedToRoot(textInstance, container.root)
    ) {
      container.state.pendingOps.push({
        op: "text",
        path: pathOf(textInstance, container.root),
        value: newText,
      });
    }
  },

  clearContainer(container) {
    for (const child of [...container.root.children]) {
      removeChildNode(container, container.root, child);
    }
  },

  /**
   * `Offscreen` / `LegacyHidden` visibility has no wire representation: the protocol
   * has no `hidden` prop, and these hooks run without emitting a `ui.patch`, so
   * mutating `props` here would desync the shadow tree from the host tree (and any
   * later `update` op carrying that prop is rejected by the Rust validator).
   * Suspense content is instead mounted/unmounted through the normal reconcile path.
   */
  hideInstance() {},

  unhideInstance() {},

  hideTextInstance() {},

  unhideTextInstance() {},
});

const rootMap = new WeakMap<ShadowNode, RootContainer>();

function findRootContainer(node: ShadowNode | ShadowText): RootContainer | undefined {
  let cursor: ShadowNode | ShadowText | null = node;
  while (cursor) {
    if (cursor.kind === "node") {
      const found = rootMap.get(cursor);
      if (found) return found;
    }
    cursor = cursor.parent;
  }
  return undefined;
}

function findNodeByHandlerId(
  node: ShadowNode | ShadowText,
  handlerId: HandlerId,
): ShadowNode | null {
  if (node.kind === "text") return null;
  if (Object.values(node.events).includes(handlerId)) return node;
  for (const child of node.children) {
    const found = findNodeByHandlerId(child, handlerId);
    if (found !== null) return found;
  }
  return null;
}

/**
 * Authorizes one `ui.event` frame.
 *
 * `rev` is the host's local revision, which can trail the VM's own revision by one or
 * more patches (the host has not yet polled them). When `rev` matches, the `nodeId`
 * path must resolve and carry `handlerId`; when it trails, the path may already be
 * stale, so the event is authorized by the handler binding alone — handler IDs are
 * unique per tree (`duplicate_handlers`), so the binding identifies exactly one node.
 */
function handleUiEvent(container: RootContainer, msg: UiEventMessage): void {
  const state = container.state;
  if (state.kind !== "synced" && state.kind !== "resyncing") return;
  if (msg.viewId !== container.viewId) return;
  // The host only ever knows revisions it has already applied; a rev from the future
  // would claim a tree the host cannot have rendered.
  if (msg.rev > state.rev) return;
  if (msg.rev === state.rev) {
    const target = resolveShadowNode(container.root, msg.nodeId);
    if (!target || target.kind !== "node") return;
    if (!Object.values(target.events).includes(msg.handlerId)) return;
  } else if (findNodeByHandlerId(container.root, msg.handlerId) === null) {
    return;
  }
  const handler = container.handlers.get(msg.handlerId);
  if (!handler) return;

  if (msg.data && typeof msg.data === "object" && !Array.isArray(msg.data)) {
    const record = msg.data as Record<string, JsonValue>;
    if ("value" in record && Object.keys(record).length === 1) {
      handler(record.value);
      return;
    }
    if ("values" in record && Object.keys(record).length === 1) {
      handler(record.values);
      return;
    }
  }
  handler(msg.data);
}

export interface PluginUiRoot {
  render(element: ReactNode): void;
  unmount(): void;
  flush(): void;
}

export function createRoot(viewId?: string, transport?: ViewTransport): PluginUiRoot {
  const activeTransport = transport ?? createGlobalTransport();
  __setDefaultTransport(activeTransport);
  __setActiveParams(activeTransport.params);

  const resolvedViewId = viewId ?? activeTransport.params.viewId ?? "main";
  const rootNode: ShadowNode = {
    kind: "node",
    type: "Stack",
    key: "root",
    props: { gap: "md" },
    events: {},
    eventIds: {},
    eventFns: {},
    children: [],
    parent: null,
  } as ShadowNode & { key?: string };
  delete (rootNode as { key?: string }).key;
  rootNode.userKey = "root";

  const container: RootContainer = {
    viewId: resolvedViewId,
    root: rootNode,
    transport: activeTransport,
    handlers: new Map(),
    nextHandlerSeq: 0,
    state: { kind: "initial", revFloor: 0 },
  };
  rootMap.set(rootNode, container);

  const fiberRoot = reconciler.createContainer(
    container,
    ConcurrentRoot,
    null,
    false,
    null,
    "",
    (error) => {
      console.error("plugin UI error:", error);
    },
    null,
  );

  const unsubscribe = activeTransport.onHostMessage((message) => {
    if (message.type === "ui.event") {
      handleUiEvent(container, message);
      return;
    }
    if (message.type === "ui.resync") {
      if (message.viewId !== container.viewId) return;
      requestResync(container, message.expectedRev);
      return;
    }
    if (message.type === "ui.closed") {
      if (message.viewId !== container.viewId) return;
      api.unmount();
      return;
    }
    __notifyHostInbound(message);
  });

  const api: PluginUiRoot = {
    render(element) {
      if (container.state.kind === "closed") return;
      reconciler.updateContainer(element, fiberRoot, null, () => undefined);
    },
    flush() {
      emitFlush(container);
    },
    unmount() {
      if (container.state.kind === "closed") return;
      clearFlushTimer(container.state);
      container.state = { kind: "closed" };
      unsubscribe();
      reconciler.updateContainer(null, fiberRoot, null, () => undefined);
      container.handlers.clear();
    },
  };

  return api;
}
