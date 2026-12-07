import { expect, test } from "nsh/test";
import { groupModels, modelLabel, prefixOf } from "./providerModelGroups";

test("models are grouped by the vendor prefix their id carries", () => {
  const groups = groupModels([
    { id: "aihub-openai/gpt-6-astra", displayName: "GPT-6 Astra" },
    { id: "codearts/glm-5.3", displayName: "GLM-5.3" },
    { id: "aihub-openai/gpt-6-astra-mini", displayName: "GPT-6 Astra Mini" },
    { id: "grok/grok-4.7", displayName: "Grok 4.7" },
  ]);
  expect(groups.map((group) => group.prefix)).toEqual([
    "aihub-openai",
    "codearts",
    "grok",
  ]);
  expect(
    groups.find((group) => group.prefix === "aihub-openai")?.models.map((model) => model.id),
  ).toEqual(["aihub-openai/gpt-6-astra", "aihub-openai/gpt-6-astra-mini"]);
});

test("an id without a prefix goes under Other, and order inside a group is kept", () => {
  expect(prefixOf({ id: "aihub-openai/gpt-6-astra" })).toBe("aihub-openai");
  expect(prefixOf({ id: "gpt-5" })).toBe("");
  expect(prefixOf({ id: "a/b/c" })).toBe("a");

  const groups = groupModels([
    { id: "relay/b" },
    { id: "gpt-5" },
    { id: "relay/a" },
    { id: "claude-opus-4" },
  ]);
  expect(groups.map((group) => group.prefix)).toEqual(["relay", ""]);
  expect(groups.find((group) => group.prefix === "relay")?.models.map((model) => model.id)).toEqual([
    "relay/b",
    "relay/a",
  ]);
  expect(groups.find((group) => group.prefix === "")?.models.map((model) => model.id)).toEqual([
    "gpt-5",
    "claude-opus-4",
  ]);
});

test("a grouped chip drops the vendor its heading already names", () => {
  const astra = { id: "aihub-openai/gpt-6-astra", displayName: "GPT-6 Astra · aihub-openai" };
  expect(modelLabel(astra, prefixOf(astra))).toBe("GPT-6 Astra");
  // 上游显示名的厂商后缀是 provider 标签，标题是路由 id：大小写与分隔符不同也算同一个。
  expect(modelLabel({ id: "runtoken/claude-opus-5-5", displayName: "Claude Opus 5.5 · runToken" }, "runtoken")).toBe(
    "Claude Opus 5.5",
  );
  expect(modelLabel({ id: "aihub-openai/gpt-6-astra", displayName: "GPT-6 Astra · AIHub" }, "aihub-openai")).toBe(
    "GPT-6 Astra",
  );
  expect(modelLabel({ id: "grok/grok-4.7", displayName: "Grok 4.7 @ 500k · Grok" }, "grok")).toBe("Grok 4.7 @ 500k");
});

test("a label keeps a suffix the group heading does not name", () => {
  expect(modelLabel({ id: "gpt-5", displayName: "GPT-5 · OpenRouter" }, "")).toBe("GPT-5 · OpenRouter");
  expect(modelLabel({ id: "relay/x", displayName: "X · Other" }, "relay")).toBe("X · Other");
  expect(modelLabel({ id: "vendor/foo", displayName: "Foo · Bar" }, "vendor")).toBe("Foo · Bar");
  expect(modelLabel({ id: "vendor/aihub-openai/gpt-6-astra", displayName: "aihub-openai/gpt-6-astra" }, "vendor")).toBe(
    "gpt-6-astra",
  );
  expect(modelLabel({ id: "vendor/foo", displayName: "Foo" }, "vendor")).toBe("Foo");
});