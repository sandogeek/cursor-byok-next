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

export interface ViewNode {
  type: NodeType | string;
  key?: string;
  props?: Record<string, JsonValue>;
  events?: Record<string, string>;
  children?: Array<ViewNode | string>;
}

export type PatchOp =
  | { op: "insert"; parentPath: string; index: number; node: ViewNode | string }
  | { op: "remove"; path: string }
  | { op: "update"; path: string; props?: Record<string, JsonValue>; events?: Record<string, string> }
  | { op: "move"; path: string; toParentPath: string; toIndex: number }
  | { op: "text"; path: string; value: string };

const ALLOWED_EVENTS = new Set(["onPress", "onChange", "onSubmit"]);

const ALLOWED_PROPS: Record<NodeType, ReadonlySet<string>> = {
  Stack: new Set(["direction", "gap", "align", "justify", "wrap", "padding", "surface"]),
  Text: new Set(["variant", "tone", "selectable", "role"]),
  Button: new Set(["label", "variant", "size", "disabled", "loading", "testID"]),
  Input: new Set(["value", "placeholder", "secret", "disabled", "keyboardType", "name", "testID"]),
  Select: new Set(["value", "options", "label", "disabled", "name", "testID"]),
  Switch: new Set(["value", "label", "disabled", "name", "testID"]),
  List: new Set(["emptyText"]),
  ListItem: new Set(["title", "subtitle", "accessory", "disabled"]),
  Form: new Set(["gap"]),
  Field: new Set(["label", "hint", "error"]),
  Badge: new Set(["label", "tone"]),
  Progress: new Set(["value", "label"]),
  Divider: new Set(["orientation"]),
};

function truncateStringProp(value: string): string {
  if (value.length <= MAX_STRING_PROP_BYTES) return value;
  return value.slice(0, MAX_STRING_PROP_BYTES);
}

function sanitizeSelectOptions(raw: JsonValue): JsonValue[] | undefined {
  if (!Array.isArray(raw)) return undefined;
  const out: JsonValue[] = [];
  for (const item of raw) {
    if (!item || typeof item !== "object" || Array.isArray(item)) continue;
    const rec = item as Record<string, JsonValue>;
    if (typeof rec.value === "string" && typeof rec.label === "string") {
      out.push({
        value: truncateStringProp(rec.value),
        label: truncateStringProp(rec.label),
      });
    }
  }
  return out;
}

export function sanitizeProps(
  type: string,
  rawProps: Record<string, JsonValue> | undefined,
): Record<string, JsonValue> {
  if (!rawProps || !NODE_TYPE_SET.has(type)) return {};
  const allowed = ALLOWED_PROPS[type as NodeType];
  const out: Record<string, JsonValue> = {};
  for (const [key, value] of Object.entries(rawProps)) {
    if (!allowed.has(key) || value === undefined || value === null) continue;
    if (key === "options") {
      const options = sanitizeSelectOptions(value);
      if (options) out.options = options;
      continue;
    }
    if (typeof value === "string") {
      out[key] = truncateStringProp(value);
      continue;
    }
    if (typeof value === "boolean") {
      out[key] = value;
      continue;
    }
    if (typeof value === "number" && Number.isFinite(value)) {
      out[key] = key === "value" && type === "Progress" ? Math.max(0, Math.min(1, value)) : value;
    }
  }
  return out;
}

export function sanitizeEvents(
  rawEvents: Record<string, JsonValue | undefined> | undefined,
): Record<string, string> {
  if (!rawEvents) return {};
  const out: Record<string, string> = {};
  for (const [name, target] of Object.entries(rawEvents)) {
    if (ALLOWED_EVENTS.has(name) && typeof target === "string" && target.length > 0) {
      out[name] = target;
    }
  }
  return out;
}

function cloneNode(node: ViewNode): ViewNode {
  return {
    type: node.type,
    ...(node.key !== undefined ? { key: node.key } : {}),
    ...(node.props !== undefined ? { props: { ...node.props } } : {}),
    ...(node.events !== undefined ? { events: { ...node.events } } : {}),
    ...(node.children !== undefined
      ? {
          children: node.children.map((child) =>
            typeof child === "string" ? child : cloneNode(child),
          ),
        }
      : {}),
  };
}

function cloneChild(child: ViewNode | string): ViewNode | string {
  return typeof child === "string" ? child : cloneNode(child);
}

function resolveChildIndex(children: Array<ViewNode | string>, segment: string): number {
  const byKey = children.findIndex((child) => typeof child !== "string" && child.key === segment);
  if (byKey >= 0) return byKey;
  if (/^\d+$/.test(segment)) {
    const idx = Number.parseInt(segment, 10);
    if (idx >= 0 && idx < children.length) return idx;
  }
  throw new Error(`patch path segment not found: ${segment}`);
}

function resolveNode(root: ViewNode, path: string): ViewNode | string {
  if (path === "root") return root;
  if (!path.startsWith("root/")) {
    throw new Error(`invalid patch path: ${path}`);
  }
  const segments = path.slice("root/".length).split("/");
  let cursor: ViewNode | string = root;
  for (const seg of segments) {
    if (typeof cursor === "string" || !cursor.children) {
      throw new Error(`cannot traverse non-container at ${seg}`);
    }
    const idx = resolveChildIndex(cursor.children, seg);
    cursor = cursor.children[idx]!;
  }
  return cursor;
}

function splitParentPath(path: string): { parentPath: string; segment: string } {
  const idx = path.lastIndexOf("/");
  if (idx <= 0 || idx === path.length - 1) {
    throw new Error(`cannot modify root path: ${path}`);
  }
  return {
    parentPath: path.slice(0, idx),
    segment: path.slice(idx + 1),
  };
}

export function applyPatch(tree: ViewNode, ops: PatchOp[]): ViewNode {
  const next = cloneNode(tree);

  for (const op of ops) {
    switch (op.op) {
      case "update": {
        const target = resolveNode(next, op.path);
        if (typeof target === "string") {
          throw new Error(`update target cannot be string: ${op.path}`);
        }
        if (op.props !== undefined) {
          target.props = { ...op.props };
        }
        if (op.events !== undefined) {
          target.events = { ...op.events };
        }
        break;
      }
      case "insert": {
        const parent = resolveNode(next, op.parentPath);
        if (typeof parent === "string") {
          throw new Error(`insert parent cannot be string: ${op.parentPath}`);
        }
        parent.children ??= [];
        const clamped = Math.max(0, Math.min(op.index, parent.children.length));
        parent.children.splice(clamped, 0, cloneChild(op.node));
        break;
      }
      case "remove": {
        const { parentPath, segment } = splitParentPath(op.path);
        const parent = resolveNode(next, parentPath);
        if (typeof parent === "string" || !parent.children) {
          throw new Error(`remove parent missing children: ${parentPath}`);
        }
        const idx = resolveChildIndex(parent.children, segment);
        parent.children.splice(idx, 1);
        break;
      }
      case "move": {
        const { parentPath: fromParentPath, segment } = splitParentPath(op.path);
        const fromParent = resolveNode(next, fromParentPath);
        if (typeof fromParent === "string" || !fromParent.children) {
          throw new Error(`move source missing children: ${fromParentPath}`);
        }
        const fromIdx = resolveChildIndex(fromParent.children, segment);
        const [moved] = fromParent.children.splice(fromIdx, 1);
        if (moved === undefined) {
          throw new Error(`missing moved child at ${op.path}`);
        }
        const toParent = resolveNode(next, op.toParentPath);
        if (typeof toParent === "string") {
          throw new Error(`move target cannot be string: ${op.toParentPath}`);
        }
        toParent.children ??= [];
        const clamped = Math.max(0, Math.min(op.toIndex, toParent.children.length));
        toParent.children.splice(clamped, 0, moved);
        break;
      }
      case "text": {
        const { parentPath, segment } = splitParentPath(op.path);
        const parent = resolveNode(next, parentPath);
        if (typeof parent === "string" || !parent.children) {
          throw new Error(`text parent missing children: ${parentPath}`);
        }
        const idx = resolveChildIndex(parent.children, segment);
        if (typeof parent.children[idx] !== "string") {
          throw new Error(`text target is not a string: ${op.path}`);
        }
        parent.children[idx] = op.value;
        break;
      }
    }
  }

  return next;
}
