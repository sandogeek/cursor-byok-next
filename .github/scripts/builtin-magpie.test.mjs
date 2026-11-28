import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import {
  buildReceipt,
  collectSdkInputs,
  collectUiInputs,
  mergeRecordedHashes,
  sha256Hex,
} from "./builtin-magpie.mjs";

test("collectUiInputs skips dist, .nsh, and .DS_Store and hashes UI sources deterministically", () => {
  const dir = mkdtempSync(join(tmpdir(), "magpie-ui-inputs-"));
  try {
    mkdirSync(join(dir, "dist"), { recursive: true });
    mkdirSync(join(dir, "assets"), { recursive: true });
    writeFileSync(join(dir, "dist/bundle.js"), "ignored");
    writeFileSync(join(dir, ".DS_Store"), "ignored");
    writeFileSync(join(dir, "App.tsx"), "export const app = 1;");
    writeFileSync(join(dir, "assets/bg.svg"), "<svg/>");

    const inputs = collectUiInputs(dir);
    assert.deepEqual(Object.keys(inputs), ["App.tsx", "assets/bg.svg"]);
    assert.equal(inputs["App.tsx"], sha256Hex(Buffer.from("export const app = 1;")));
    assert.equal(inputs["assets/bg.svg"], sha256Hex(Buffer.from("<svg/>")));

    const receipt = buildReceipt({
      bundleSha256: sha256Hex(Buffer.from("bundle")),
      inputs,
    });
    assert.equal(receipt.schema, 1);
    assert.equal(receipt.bundler, "esbuild");
    assert.equal(receipt.release, true);
    assert.equal(receipt.bundlePath, "dist/bundle.js");
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test("collectSdkInputs keys SDK source files under plugin-ui/ prefix", () => {
  const dir = mkdtempSync(join(tmpdir(), "magpie-sdk-inputs-"));
  try {
    writeFileSync(join(dir, "index.ts"), "export {};\n");
    const inputs = collectSdkInputs(dir);
    assert.deepEqual(Object.keys(inputs), ["plugin-ui/index.ts"]);
    assert.equal(inputs["plugin-ui/index.ts"], sha256Hex(Buffer.from("export {};\n")));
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
