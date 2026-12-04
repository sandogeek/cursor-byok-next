import type { ProtocolKind } from "cursor-byok-next/native";

export function withScheme(raw: string): string {
  const value = raw.trim();
  if (!value) return "";
  if (/^[a-z][a-z0-9+.-]*:\/\//i.test(value)) {
    return value.replace(/^(?:https?:\/\/)*(https?)(?=:\/\/)/i, (_, scheme: string) =>
      scheme.toLowerCase(),
    );
  }
  return `https://${value}`;
}

/** Magpie's `respellURL`: Anthropic keeps the root; OpenAI's two gain `/v1` on a bare host. */
export function respellUrl(raw: string, protocol: ProtocolKind): string {
  let url = withScheme(raw).replace(/\/+$/, "");
  if (!url) return "";
  if (protocol === "anthropic") return url.replace(/\/v1$/, "");
  if (/\/v\d+[a-z]*$/.test(url) || !/^https?:\/\/[^/]+$/.test(url)) return url;
  return `${url}/v1`;
}

export function urlHint(protocol: ProtocolKind): string {
  return protocol === "anthropic" ? "https://…" : "https://…/v1";
}

export function typedIds(raw: string): string[] {
  const seen = new Set<string>();
  const ids: string[] = [];
  for (const part of raw.split(/[,，]/)) {
    const id = part.trim();
    if (!id || seen.has(id)) continue;
    seen.add(id);
    ids.push(id);
  }
  return ids;
}

export function endpointFor(raw: string, protocol: ProtocolKind): string {
  const trimmed = respellUrl(raw, protocol).replace(/\/+$/, "");
  if (!trimmed) return "";
  const suffix =
    protocol === "openai-chat"
      ? "/chat/completions"
      : protocol === "openai-responses"
        ? "/responses"
        : "/messages";
  if (trimmed.endsWith(suffix)) return trimmed;
  try {
    const path = new URL(trimmed).pathname.replace(/\/+$/, "");
    if (!path) return `${trimmed}/v1${suffix}`;
    return `${trimmed}${suffix}`;
  } catch {
    return trimmed;
  }
}

export const ALL_PROTOCOLS: ProtocolKind[] = [
  "openai-chat",
  "openai-responses",
  "anthropic",
];
