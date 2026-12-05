import { expect, test } from "nsh/test";
import { groupModels, makerOf } from "./providerModelGroups";

test("models are grouped under the vendor their id names, in Magpie's order", () => {
  const groups = groupModels([
    { id: "codearts/glm-5.3", displayName: "GLM-5.3" },
    { id: "codearts/deepseek-v4.1-flash-1017", displayName: "DeepSeek-V4.1-Flash-1017" },
    { id: "codearts/kimi-k3.1-pro", displayName: "Kimi-K3.1-Pro" },
    { id: "openai/gpt-5", displayName: "GPT-5" },
    { id: "anthropic/claude-opus-4", displayName: "Claude Opus 4" },
  ]);
  expect(groups.map((group) => group.maker)).toEqual([
    "anthropic",
    "openai",
    "deepseek",
    "moonshot",
    "zhipu",
  ]);
  expect(groups.find((group) => group.maker === "zhipu")?.models.map((model) => model.id)).toEqual([
    "codearts/glm-5.3",
  ]);
});

test("a model no vendor names goes under Other, and order inside a group is kept", () => {
  expect(makerOf({ id: "relay/unknown-model" })).toBe("other");
  expect(makerOf({ id: "relay/qwen3-coder" })).toBe("qwen");
  expect(makerOf({ id: "relay/o3-mini" })).toBe("openai");
  expect(makerOf({ id: "relay/o3-custom-suffix", displayName: "o3" })).toBe("openai");
  expect(makerOf({ id: "relay/gemma-3" })).toBe("google");

  const groups = groupModels([
    { id: "relay/b" },
    { id: "relay/a" },
    { id: "relay/x" },
  ]);
  expect(groups.map((group) => group.maker)).toEqual(["other"]);
  expect(groups[0]?.models.map((model) => model.id)).toEqual([
    "relay/b",
    "relay/a",
    "relay/x",
  ]);
});