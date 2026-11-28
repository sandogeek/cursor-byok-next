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
  NODE_TYPE_SET,
  type JsonValue,
  type NodeType,
  type PatchOp,
  type UiEventMessage,
  type ViewNode,
} from "./protocol.ts";

const MAX_PATCH_OPS_PER_BATCH = 500;
const FRAME_COALESCE_MS = 16;

interface ShadowNode {
  kind: "node";
  type: NodeType;
  userKey?: string;
  props: Record<string, JsonValue>;
  events: Record<string, string>;
  eventIds: Record<string, string>;
  children: Array<ShadowNode | ShadowText>;
  parent: ShadowNode | null;
}

interface ShadowText {
  kind: "text";
  text: string;
  parent: ShadowNode | null;
}

interface RootContainer {
  viewId: string;
  root: ShadowNode;
  transport: ViewTransport;
  handlers: Map<string, (data: unknown) => void>;
  nextHandlerSeq: number;
  rev: number;
  hasRenderedInitial: boolean;
  resyncRequested: boolean;
  closed: boolean;
  pendingOps: PatchOp[];
  lastSentAtMs: number;
  flushTimer: ReturnType<typeof setTimeout> | null;
  pendingFlush: boolean;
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

function sanitizeUserKey(raw: string | null | undefined): string | undefined {
  if (typeof raw !== "string" || raw.length === 0) return undefined;
  const cleaned = raw.replaceAll("/", "_");
  return cleaned.length > 0 ? cleaned : undefined;
}

function splitPropsAndEvents(
  rawProps: RawProps,
  container: RootContainer,
  existing?: ShadowNode,
): {
  props: Record<string, JsonValue>;
  events: Record<string, string>;
  eventIds: Record<string, string>;
} {
  const props: Record<string, JsonValue> = {};
  const events: Record<string, string> = {};
  const eventIds: Record<string, string> = existing ? { ...existing.eventIds } : {};
  const activeEventNames = new Set<string>();

  for (const [key, value] of Object.entries(rawProps)) {
    if (key === "children" || key === "key" || key === "ref") continue;
    if (EVENT_NAMES.has(key) && typeof value === "function") {
      activeEventNames.add(key);
      let handlerId = eventIds[key];
      if (!handlerId) {
        container.nextHandlerSeq += 1;
        handlerId = `h_${container.nextHandlerSeq}`;
        eventIds[key] = handlerId;
      }
      container.handlers.set(handlerId, value as (data: unknown) => void);
      events[key] = handlerId;
      continue;
    }
    if (typeof value === "function" || value === undefined) continue;
    const json = sanitizeJsonValue(value);
    if (json !== undefined) {
      props[key] = json;
    }
  }

  if (existing) {
    for (const [eventName, handlerId] of Object.entries(existing.eventIds)) {
      if (!activeEventNames.has(eventName)) {
        container.handlers.delete(handlerId);
        delete eventIds[eventName];
      }
    }
  }

  return { props, events, eventIds };
}

function unregisterHandlers(node: ShadowNode | ShadowText, container: RootContainer): void {
  if (node.kind === "text") return;
  for (const handlerId of Object.values(node.eventIds)) {
    container.handlers.delete(handlerId);
  }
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
      segments.push(cursor.userKey);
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

function emitFlush(container: RootContainer): void {
  if (container.closed) return;
  if (container.flushTimer !== null) {
    clearTimeout(container.flushTimer);
    container.flushTimer = null;
  }
  container.pendingFlush = false;

  if (!container.hasRenderedInitial || container.resyncRequested || container.pendingOps.length > MAX_PATCH_OPS_PER_BATCH) {
    container.hasRenderedInitial = true;
    container.resyncRequested = false;
    container.pendingOps = [];
    container.rev += 1;
    container.lastSentAtMs = Date.now();
    container.transport.sendUi({
      type: "ui.render",
      version: 1,
      viewId: container.viewId,
      rev: container.rev,
      tree: serializeNode(container.root),
    });
    return;
  }

  if (container.pendingOps.length === 0) return;

  const baseRev = container.rev;
  container.rev += 1;
  const ops = container.pendingOps;
  container.pendingOps = [];
  container.lastSentAtMs = Date.now();
  container.transport.sendUi({
    type: "ui.patch",
    version: 1,
    viewId: container.viewId,
    rev: container.rev,
    baseRev,
    ops,
  });
}

function scheduleFlush(container: RootContainer, immediate: boolean): void {
  if (container.closed) return;
  if (immediate || container.lastSentAtMs === 0) {
    emitFlush(container);
    return;
  }
  const elapsed = Date.now() - container.lastSentAtMs;
  if (elapsed >= FRAME_COALESCE_MS) {
    emitFlush(container);
    return;
  }
  container.pendingFlush = true;
  if (container.flushTimer === null) {
    container.flushTimer = setTimeout(() => {
      container.flushTimer = null;
      if (container.pendingFlush) {
        emitFlush(container);
      }
    }, Math.max(1, FRAME_COALESCE_MS - elapsed));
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
  const isMove = child.parent !== null;
  if (isMove) {
    const fromConnected = isConnectedToRoot(child, container.root);
    const oldPath = fromConnected ? pathOf(child, container.root) : null;
    removeFromParent(child);
    const toIndex = beforeChild ? parent.children.indexOf(beforeChild) : parent.children.length;
    const clampedIndex = toIndex < 0 ? parent.children.length : toIndex;
    parent.children.splice(clampedIndex, 0, child);
    child.parent = parent;
    if (container.hasRenderedInitial && isConnectedToRoot(parent, container.root)) {
      if (oldPath !== null) {
        container.pendingOps.push({
          op: "move",
          path: oldPath,
          toParentPath: pathOf(parent, container.root),
          toIndex: clampedIndex,
        });
      } else {
        container.pendingOps.push({
          op: "insert",
          parentPath: pathOf(parent, container.root),
          index: clampedIndex,
          node: serializeChild(child),
        });
      }
    }
    return;
  }

  const index = beforeChild ? parent.children.indexOf(beforeChild) : parent.children.length;
  const clampedIndex = index < 0 ? parent.children.length : index;
  parent.children.splice(clampedIndex, 0, child);
  child.parent = parent;
  if (container.hasRenderedInitial && isConnectedToRoot(parent, container.root)) {
    container.pendingOps.push({
      op: "insert",
      parentPath: pathOf(parent, container.root),
      index: clampedIndex,
      node: serializeChild(child),
    });
  }
}

function removeChildNode(
  container: RootContainer,
  parent: ShadowNode,
  child: ShadowNode | ShadowText,
): void {
  const connected = container.hasRenderedInitial && isConnectedToRoot(child, container.root);
  const path = connected ? pathOf(child, container.root) : null;
  removeFromParent(child);
  unregisterHandlers(child, container);
  if (path !== null) {
    container.pendingOps.push({ op: "remove", path });
  }
}

type UpdatePayload = {
  props: Record<string, JsonValue>;
  events: Record<string, string>;
  eventIds: Record<string, string>;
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

  createInstance(type, rawProps, rootContainer, _hostContext, internalHandle) {
    if (!NODE_TYPE_SET.has(type)) {
      throw new Error(`Unsupported plugin UI element: ${String(type)}`);
    }
    const userKey = sanitizeUserKey((internalHandle as { key?: string | null } | null)?.key);
    const { props, events, eventIds } = splitPropsAndEvents(rawProps, rootContainer);
    return {
      kind: "node",
      type,
      userKey,
      props,
      events,
      eventIds,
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
    parent.children.push(child);
    child.parent = parent;
  },

  finalizeInitialChildren() {
    return false;
  },

  prepareUpdate(instance, _type, _oldProps, newProps, rootContainer) {
    const next = splitPropsAndEvents(newProps, rootContainer, instance);
    const propsChanged = !jsonEqual(instance.props, next.props);
    const eventsChanged = !jsonEqual(instance.events, next.events);
    if (!propsChanged && !eventsChanged) return null;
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
    const eventsChanged = !jsonEqual(instance.events, updatePayload.events);
    instance.props = updatePayload.props;
    instance.events = updatePayload.events;
    instance.eventIds = updatePayload.eventIds;
    if (container && container.hasRenderedInitial && isConnectedToRoot(instance, container.root)) {
      const op: PatchOp = {
        op: "update",
        path: pathOf(instance, container.root),
      };
      if (propsChanged) op.props = { ...instance.props };
      if (eventsChanged) op.events = { ...instance.events };
      container.pendingOps.push(op);
    }
  },

  commitTextUpdate(textInstance, _oldText, newText) {
    textInstance.text = newText;
    const container = findRootContainer(textInstance);
    if (container && container.hasRenderedInitial && isConnectedToRoot(textInstance, container.root)) {
      container.pendingOps.push({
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

  hideInstance(instance) {
    instance.props = { ...instance.props, hidden: true };
  },

  unhideInstance(instance) {
    const next = { ...instance.props };
    delete next.hidden;
    instance.props = next;
  },

  hideTextInstance(textInstance) {
    textInstance.text = "";
  },

  unhideTextInstance(textInstance, text) {
    textInstance.text = text;
  },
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

function handleUiEvent(container: RootContainer, msg: UiEventMessage): void {
  if (container.closed || msg.viewId !== container.viewId) return;
  const handler = container.handlers.get(msg.event);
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
    rev: 0,
    hasRenderedInitial: false,
    resyncRequested: false,
    closed: false,
    pendingOps: [],
    lastSentAtMs: 0,
    flushTimer: null,
    pendingFlush: false,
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

  let unmounted = false;
  const unsubscribe = activeTransport.onHostMessage((message) => {
    if (message.type === "ui.event") {
      handleUiEvent(container, message);
      return;
    }
    if (message.type === "ui.resync") {
      if (message.viewId !== container.viewId) return;
      container.rev = Math.max(container.rev, message.expectedRev);
      container.resyncRequested = true;
      emitFlush(container);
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
      if (unmounted) return;
      reconciler.updateContainer(element, fiberRoot, null, () => undefined);
    },
    flush() {
      emitFlush(container);
    },
    unmount() {
      if (unmounted) return;
      unmounted = true;
      container.closed = true;
      if (container.flushTimer !== null) {
        clearTimeout(container.flushTimer);
        container.flushTimer = null;
      }
      unsubscribe();
      reconciler.updateContainer(null, fiberRoot, null, () => undefined);
      container.handlers.clear();
    },
  };

  return api;
}
