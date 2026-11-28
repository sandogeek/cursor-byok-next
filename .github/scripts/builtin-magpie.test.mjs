import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import {
  buildReceipt,
  collectUiInputs,
  mergeRecordedHashes,
  parseExpectedNshVersion,
  parseNshVersion,
  sha256Hex,
} from "./builtin-magpie.mjs";

test("parseNshVersion and parseExpectedNshVersion extract pinned SemVer", () => {
  assert.equal(parseNshVersion("nsh 0.7.2 (0c29b5e)\n"), "0.7.2");
  assert.throws(() => parseNshVersion("unknown"), /unexpected `nsh --version` output/);

  assert.equal(
    parseExpectedNshVersion('nsh-core = "=0.7.2"\nnsh-engine = { version = "=0.7.2" }\n'),
    "0.7.2",
  );
  assert.throws(() => parseExpectedNshVersion("[dependencies]\n"), /nsh-core/);
});

test("collectUiInputs skips .nsh and .DS_Store and hashes UI sources deterministically", () => {
  const dir = mkdtempSync(join(tmpdir(), "magpie-ui-inputs-"));
  try {
    mkdirSync(join(dir, ".nsh/out"), { recursive: true });
    mkdirSync(join(dir, "assets"), { recursive: true });
    writeFileSync(join(dir, ".nsh/out/bundle.js"), "ignored");
    writeFileSync(join(dir, ".DS_Store"), "ignored");
    writeFileSync(join(dir, "App.tsx"), "export const app = 1;");
    writeFileSync(join(dir, "assets/bg.svg"), "<svg/>");

    const inputs = collectUiInputs(dir);
    assert.deepEqual(Object.keys(inputs), ["App.tsx", "assets/bg.svg"]);
    assert.equal(inputs["App.tsx"], sha256Hex(Buffer.from("export const app = 1;")));
    assert.equal(inputs["assets/bg.svg"], sha256Hex(Buffer.from("<svg/>")));

    const receipt = buildReceipt({
      nshVersion: "0.7.2",
      bundleSha256: sha256Hex(Buffer.from("bundle")),
      inputs,
    });
    assert.equal(receipt.schema, 1);
    assert.equal(receipt.release, true);
    assert.equal(receipt.bundlePath, ".nsh/out/bundle.js");
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test("mergeRecordedHashes appends new version and refuses overwriting existing versions", () => {
  const initial = {
    "0.1.0": { "plugin.json": "aaa" },
  };
  const updated = mergeRecordedHashes(initial, "0.2.0", {
    "ui/bundle.js": "ccc",
    "plugin.json": "bbb",
  });
  assert.deepEqual(Object.keys(updated), ["0.1.0", "0.2.0"]);
  assert.deepEqual(Object.keys(updated["0.2.0"]), ["plugin.json", "ui/bundle.js"]);

  assert.throws(
    () => mergeRecordedHashes(updated, "0.2.0", { "plugin.json": "ddd" }),
    /already has an entry for version 0.2.0/,
  );
});
