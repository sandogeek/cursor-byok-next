export type JsonPrimitive = string | number | boolean | null;
export type JsonValue = JsonPrimitive | JsonValue[] | { [key: string]: JsonValue };

export const NODE_TYPES = [
  "Stack",
  "Text",
  "Button",
  "Input",
  "Select",
  "Switch",
  "List",
  "ListItem",
  "Form",
  "Field",
  "Badge",
  "Progress",
  "Divider",
] as const;

export type NodeType = (typeof NODE_TYPES)[number];

export const NODE_TYPE_SET: ReadonlySet<string> = new Set(NODE_TYPES);

export const MAX_STRING_PROP_BYTES = 4096;
export const MAX_TEXT_NODE_BYTES = 16384;
export const MAX_TREE_BYTES = 256 * 1024;
export const MAX_TREE_NODES = 2000;
export const MAX_TREE_DEPTH = 32;
export const MAX_PATCH_OPS = 500;

const ALL_DIGITS_RE = /^\d+$/;

export function utf8ByteLength(value: string): number {
  let bytes = 0;
  for (const ch of value) {
    const cp = ch.codePointAt(0)!;
    if (cp <= 0x7f) bytes += 1;
    else if (cp <= 0x7ff) bytes += 2;
    else if (cp <= 0xffff) bytes += 3;
    else bytes += 4;
  }
  return bytes;
}

export function encodePathSegment(key: string): string {
  const escaped = key.replaceAll("%", "%25").replaceAll("/", "%2F");
  if (ALL_DIGITS_RE.test(escaped)) {
    const firstCode = escaped.charCodeAt(0).toString(16).toUpperCase();
    return `%${firstCode}${escaped.slice(1)}`;
  }
  return escaped;
}

export function decodePathSegment(segment: string): string | null {
  if (segment.length === 0) return null;
  let out = "";
  for (let i = 0; i < segment.length; i += 1) {
    const ch = segment[i]!;
    if (ch !== "%") {
      out += ch;
      continue;
    }
    const hex = segment.slice(i + 1, i + 3).toUpperCase();
    if (hex === "25") {
      out += "%";
    } else if (hex === "2F") {
      out += "/";
    } else if (/^3[0-9]$/.test(hex)) {
      out += String.fromCharCode(Number.parseInt(hex, 16));
    } else {
      return null;
    }
    i += 2;
  }
  return out;
}

/**
 * A declarative view node.
 *
 * `events` maps a host event name (`onPress` / `onChange` / `onSubmit`) to the opaque
 * handler ID the SDK registered for that closure. The ID is not an event name: it is
 * the key the Rust host echoes back in `ui.event.handlerId` so the SDK can find the
 * exact closure. Same shape on the host: `PluginViewTree` dispatches the ID, never the
 * event name.
 */
export type ViewNode = {
  type: NodeType;
  key?: string;
  props?: Record<string, JsonValue>;
  events?: Record<string, HandlerId>;
  children?: Array<ViewNode | string>;
};

/** Opaque per-root handler token (`h_N`) minted by the plugin UI SDK. */
export type HandlerId = string;

export type PatchOp =
  | { op: "insert"; parentPath: string; index: number; node: ViewNode | string }
  | { op: "remove"; path: string }
  | { op: "update"; path: string; props?: Record<string, JsonValue>; events?: Record<string, HandlerId> }
  | { op: "move"; path: string; toParentPath: string; toIndex: number }
  | { op: "text"; path: string; value: string };

export type HostParams = {
  pluginId: string;
  viewId: string;
  instanceId?: string;
  locale?: string;
  appearance?: "system" | "light" | "dark";
  [key: string]: JsonValue | undefined;
};

export type UiRenderMessage = {
  type: "ui.render";
  version: 1;
  viewId: string;
  rev: number;
  tree: ViewNode;
};

export type UiPatchMessage = {
  type: "ui.patch";
  version: 1;
  viewId: string;
  rev: number;
  baseRev: number;
  ops: PatchOp[];
};

export type UiOutboundMessage = UiRenderMessage | UiPatchMessage;

export type UiEventMessage = {
  type: "ui.event";
  viewId: string;
  rev: number;
  nodeId: string;
  /** Handler ID echoed from `ViewNode.events`, not the host event name. */
  handlerId: string;
  data?: JsonValue;
};

export type UiResyncMessage = {
  type: "ui.resync";
  viewId: string;
  expectedRev: number;
};

export type UiClosedMessage = {
  type: "ui.closed";
  viewId: string;
};

export type PluginEnvMessage = {
  type: "plugin.env";
  appearance?: "system" | "light" | "dark";
  locale?: string;
  params?: HostParams;
};

export type PluginEventMessage = {
  type: "plugin.event";
  event: string;
  seq: number;
  payload: JsonValue;
};

export type UiInboundMessage =
  | UiEventMessage
  | UiResyncMessage
  | UiClosedMessage
  | PluginEnvMessage
  | PluginEventMessage;
