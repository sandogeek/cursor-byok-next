//! The provider page's models by maker, as Magpie's editor groups them: a
//! model's vendor stands over its chips, in a fixed order, and the models a
//! vendor's id doesn't name go under Other last.

/** A model's vendor, by the name the model carries. */
export type ModelMaker =
  | "anthropic"
  | "openai"
  | "google"
  | "deepseek"
  | "xai"
  | "qwen"
  | "moonshot"
  | "zhipu"
  | "minimax"
  | "mistral"
  | "xiaomi"
  | "stepfun"
  | "other";

/** The order the groups are drawn in, as Magpie's maker list has it. */
export const MAKER_ORDER: ModelMaker[] = [
  "anthropic",
  "openai",
  "google",
  "deepseek",
  "xai",
  "qwen",
  "moonshot",
  "zhipu",
  "minimax",
  "mistral",
  "xiaomi",
  "stepfun",
  "other",
];

const TOKENS: Partial<Record<ModelMaker, string[]>> = {
  anthropic: ["claude", "anthropic"],
  openai: ["gpt", "chatgpt", "codex", "o1", "o3", "o4", "davinci"],
  google: ["gemini", "gemma", "learnlm"],
  deepseek: ["deepseek"],
  xai: ["grok", "xai"],
  qwen: ["qwen", "qwq"],
  moonshot: ["kimi", "moonshot"],
  zhipu: ["glm", "chatglm", "zhipu"],
  minimax: ["minimax", "abab"],
  mistral: ["mistral", "mixtral", "codestral", "pixtral", "devstral"],
  xiaomi: ["mimo", "mimocode"],
  stepfun: ["stepfun"],
};

const words = (model: { id: string; displayName?: string | null }): string[] =>
  `${model.id} ${model.displayName ?? ""}`
    .toLowerCase()
    .split(/[^a-z0-9]+/)
    .filter(Boolean);

/** The vendor a model's id or display name names, else Other. */
export function makerOf(model: { id: string; displayName?: string | null }): ModelMaker {
  const tokens = words(model);
  for (const maker of MAKER_ORDER) {
    const known = TOKENS[maker];
    if (!known) continue;
    if (
      tokens.some((token) =>
        known.some(
          (name) =>
            token === name ||
            (token.startsWith(name) && /^\d/.test(token.slice(name.length))),
        ),
      )
    ) {
      return maker;
    }
  }
  return "other";
}

/** Models grouped by maker, groups in the fixed order, provider order kept. */
export function groupModels<T extends { id: string; displayName?: string | null }>(
  models: T[],
): { maker: ModelMaker; models: T[] }[] {
  const groups = new Map<ModelMaker, T[]>();
  for (const model of models) {
    const maker = makerOf(model);
    const listed = groups.get(maker);
    if (listed) listed.push(model);
    else groups.set(maker, [model]);
  }
  return MAKER_ORDER.filter((maker) => groups.has(maker)).map((maker) => ({
    maker,
    models: groups.get(maker) ?? [],
  }));
}