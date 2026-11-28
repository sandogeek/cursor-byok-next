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

export type ViewNode = {
  type: NodeType;
  key?: string;
  props?: Record<string, JsonValue>;
  events?: Record<string, string>;
  children?: Array<ViewNode | string>;
};

export type PatchOp =
  | { op: "insert"; parentPath: string; index: number; node: ViewNode | string }
  | { op: "remove"; path: string }
  | { op: "update"; path: string; props?: Record<string, JsonValue>; events?: Record<string, string> }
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
  event: string;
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
