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

/** Magpie's `respellURL`: Anthropic keeps the root; OpenAI gains `/v1` and Gemini `/v1beta` on a bare host. */
export function respellUrl(raw: string, protocol: ProtocolKind): string {
  let url = withScheme(raw).replace(/\/+$/, "");
  if (!url) return "";
  if (protocol === "anthropic") return url.replace(/\/v1$/, "");
  if (/\/v\d+[a-z]*$/.test(url) || !/^https?:\/\/[^/]+$/.test(url)) return url;
  return `${url}/${protocol === "gemini" ? "v1beta" : "v1"}`;
}

export function urlHint(protocol: ProtocolKind): string {
  if (protocol === "anthropic") return "https://…";
  return protocol === "gemini" ? "https://…/v1beta" : "https://…/v1";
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
