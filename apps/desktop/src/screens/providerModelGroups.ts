//! Models grouped by the vendor prefix their id carries: `aihub-openai` for
//! `aihub-openai/gpt-6-astra`. Ids without a prefix fall under Other.

/** The vendor prefix a model's id carries before its first slash, `""` when it has none. */
export function prefixOf(model: { id: string }): string {
  const cut = model.id.indexOf("/");
  return cut > 0 ? model.id.slice(0, cut) : "";
}

/**
 * Models grouped by prefix: groups keep first-appearance order, and the
 * models inside a group keep the provider's own order.
 */
export function groupModels<T extends { id: string }>(
  models: T[],
): { prefix: string; models: T[] }[] {
  const groups = new Map<string, T[]>();
  for (const model of models) {
    const prefix = prefixOf(model);
    const listed = groups.get(prefix);
    if (listed) listed.push(model);
    else groups.set(prefix, [model]);
  }
  return [...groups.entries()].map(([prefix, models]) => ({ prefix, models }));
}

/** Letters and digits only, so `AIHub` and `aihub-openai` compare as one vendor. */
function compactVendor(text: string): string {
  return text.toLowerCase().replace(/[^a-z0-9]/g, "");
}

/**
 * The model's own name inside a group: drops the trailing ` · <vendor>` that
 * repeats the group heading. The display suffix is the upstream provider's
 * label (`AIHub`), while the heading is its routing id (`aihub-openai`), so
 * comparison ignores case and separators and accepts a label prefix.
 */
export function modelLabel(
  model: { id: string; displayName: string },
  vendor: string,
): string {
  const raw = model.displayName || model.id;
  const own = raw.includes("/") ? raw.slice(raw.lastIndexOf("/") + 1) : raw;
  if (!vendor) return own;
  const cut = own.lastIndexOf(" · ");
  if (cut < 0) return own;
  const suffix = compactVendor(own.slice(cut + 3));
  const heading = compactVendor(vendor);
  if (suffix.length < 3 || !heading.startsWith(suffix)) return own;
  return own.slice(0, cut);
}