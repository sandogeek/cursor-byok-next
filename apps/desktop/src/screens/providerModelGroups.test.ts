import { expect, test } from "nsh/test";
import { groupModels, prefixOf } from "./providerModelGroups";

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