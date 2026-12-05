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