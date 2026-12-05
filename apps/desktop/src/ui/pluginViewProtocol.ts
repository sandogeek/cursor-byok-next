import {
  decodePathSegment,
  encodePathSegment,
  MAX_STRING_PROP_BYTES,
  MAX_TEXT_NODE_BYTES,
  MAX_TREE_BYTES,
  MAX_TREE_DEPTH,
  MAX_TREE_NODES,
  NODE_TYPES,
  NODE_TYPE_SET,
  utf8ByteLength,
  VIEW_PROTOCOL_SCHEMA,
  type HandlerId,
  type JsonPrimitive,
  type JsonValue,
  type NodeType,
  type ViewNode,
} from "../../../../packages/plugin-ui/src/protocol";

export type { HandlerId, JsonPrimitive, JsonValue, NodeType, ViewNode };
export {
  decodePathSegment,
  encodePathSegment,
  MAX_STRING_PROP_BYTES,
  MAX_TEXT_NODE_BYTES,
  MAX_TREE_BYTES,
  MAX_TREE_DEPTH,
  MAX_TREE_NODES,
  NODE_TYPES,
  NODE_TYPE_SET,
  utf8ByteLength,
};

export function truncateUtf8Bytes(value: string, maxBytes: number): string {
  if (maxBytes <= 0) return "";
  let bytes = 0;
  let end = 0;
  for (const ch of value) {
    const cp = ch.codePointAt(0)!;
    const charBytes = cp <= 0x7f ? 1 : cp <= 0x7ff ? 2 : cp <= 0xffff ? 3 : 4;
    if (bytes + charBytes > maxBytes) break;
    bytes += charBytes;
    end += ch.length;
  }
  return end === value.length ? value : value.slice(0, end);
}

function truncateStringProp(value: string): string {
  return truncateUtf8Bytes(value, MAX_STRING_PROP_BYTES);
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

type PropKind = { kind: string; values?: string[] };

function nodeSchema(type: string): { props: Record<string, PropKind>; events: string[] } | undefined {
  if (!NODE_TYPE_SET.has(type)) return undefined;
  return VIEW_PROTOCOL_SCHEMA.nodes[type as NodeType] as {
    props: Record<string, PropKind>;
    events: string[];
  };
}

export function sanitizeProps(
  type: string,
  rawProps: Record<string, JsonValue> | undefined,
): Record<string, JsonValue> {
  const spec = nodeSchema(type);
  if (!rawProps || !spec) return {};
  const out: Record<string, JsonValue> = {};
  for (const [key, value] of Object.entries(rawProps)) {
    const prop = spec.props[key];
    if (!prop || value === undefined || value === null) continue;
    switch (prop.kind) {
      case "selectOptions": {
        const options = sanitizeSelectOptions(value);
        if (options) out[key] = options;
        break;
      }
      case "string":
        if (typeof value === "string") out[key] = truncateStringProp(value);
        break;
      case "boolean":
        if (typeof value === "boolean") out[key] = value;
        break;
      case "number":
        if (typeof value === "number" && Number.isFinite(value)) {
          out[key] = key === "value" && type === "Progress" ? Math.max(0, Math.min(1, value)) : value;
        }
        break;
      case "enum":
        if (typeof value === "string" && prop.values?.includes(value)) out[key] = value;
        break;
      default:
        break;
    }
  }
  return out;
}

export function sanitizeEvents(
  rawEvents: Record<string, JsonValue | undefined> | undefined,
  type?: string,
): Record<string, HandlerId> {
  if (!rawEvents) return {};
  const allowed = new Set(
    type !== undefined ? (nodeSchema(type)?.events ?? []) : ["onPress", "onChange", "onSubmit"],
  );
  const out: Record<string, HandlerId> = {};
  for (const [eventName, handlerId] of Object.entries(rawEvents)) {
    if (allowed.has(eventName) && typeof handlerId === "string" && handlerId.length > 0) {
      out[eventName] = handlerId;
    }
  }
  return out;
}
