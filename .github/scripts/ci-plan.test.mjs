import assert from "node:assert/strict";
import test from "node:test";
import { downloadRows, plan, platforms, scopeFor, selectScope } from "./ci-plan.mjs";
import { findCi } from "./find-ci.mjs";

const targets = ["linux-aarch64", "linux-x86_64", "macos-aarch64", "macos-x86_64", "windows-x86_64"];

test("skip compilation only for known documentation paths", () => {
  assert.equal(scopeFor(["README.md", "docs/protocol/a.md", "apps/desktop/docs/CI.md"]), "docs");
  assert.deepEqual(plan("docs").matrix, []);
  for (const path of ["apps/desktop/src/prompt.md", "apps/desktop/App.tsx", "crates/a/src/lib.rs", "protocols/cursor/a.proto"]) {
    assert.equal(scopeFor(["README.md", path]), "smoke");
  }
  assert.deepEqual(plan("smoke").matrix.map((p) => p.platform), ["linux-x86_64"]);
});

test("build inputs, manual runs and missing push bases select all platforms", () => {
  for (const path of ["apps/desktop/nsh.json", "Cargo.lock", "apps/desktop/Cargo.toml", "rust-toolchain.toml", "apps/desktop/build.rs", ".cargo/config.toml", ".github/actions/package-desktop/action.yml", ".github/workflows/ci.yml", ".github/scripts/find-ci.mjs"]) {
    assert.equal(scopeFor(["README.md", "a.rs", path]), "full", path);
  }
  assert.equal(scopeFor([]), "full");
  assert.equal(selectScope({}), "full");
  assert.equal(selectScope({ BASE_SHA: "0".repeat(40) }), "full");
  assert.deepEqual(plan("full").matrix.map((p) => p.platform).sort(), targets);
});

test("release checks override the caller event and never schedule packages", () => {
  for (const event of ["push", "workflow_dispatch"]) {
    const scope = selectScope({ GITHUB_EVENT_NAME: event, SKIP_PACKAGE: "true" });
    assert.deepEqual(plan(scope), { scope: "checks", matrix: [] });
  }
});

test("release links and the matrix cover the same five updater archives", () => {
  const rows = downloadRows("owner/repo", "1.2.3").split("\n");
  assert.equal(rows.length, targets.length);
  for (const platform of targets) {
    const ext = platform.startsWith("windows") ? "zip" : "tar.gz";
    const link = `https://github.com/owner/repo/releases/download/v1.2.3/Cursor-BYOK-Next-1.2.3-${platform}.${ext}`;
    assert.equal(rows.filter((row) => row.includes(`(${link})`)).length, 1);
  }
  assert.equal(platforms.find((p) => p.platform === "macos-x86_64").rust_target, "x86_64-apple-darwin");
});

const run = { id: 42, head_sha: "abc", head_branch: "main", conclusion: "success", event: "push" };
const checks = ["Repository checks", "Rust (ubuntu-24.04)", "Rust (macos-15)", "Rust (windows-latest)"];
const full = [...checks, ...targets.map((name) => `Package (${name})`)];
const packages = targets.map((name) => ({ name: `package-${name}`, expired: false }));
function lookup({ runs = [run], passed = full, artifacts = packages } = {}) {
  return findCi("abc", false, (path) => {
    if (path.startsWith("workflows/ci.yml/runs?")) return { workflow_runs: runs };
    if (path.startsWith("runs/42/jobs?")) return { jobs: full.map((name) => ({ name, conclusion: passed.includes(name) ? "success" : "skipped" })) };
    if (path.startsWith("runs/42/artifacts?")) return { artifacts };
    assert.fail(`unexpected API request: ${path}`);
  });
}

test("docs-only, unrelated runs or force rebuild cannot waive release checks", () => {
  const rerun = { ciPassed: false, reuseRunId: "" };
  assert.deepEqual(lookup({ passed: ["Repository checks"] }), rerun);
  assert.deepEqual(lookup({ passed: full.filter((name) => name !== "Rust (macos-15)") }), rerun);
  for (const changes of [{ event: "pull_request" }, { head_branch: "other" }, { head_sha: "def" }, { conclusion: "failure" }]) {
    assert.deepEqual(lookup({ runs: [{ ...run, ...changes, id: 10 }] }), rerun);
  }
  assert.deepEqual(findCi("abc", true, () => assert.fail("force must not query GitHub")), rerun);
});

test("smoke builds and partial or expired archives reuse checks only", () => {
  const rebuild = { ciPassed: true, reuseRunId: "" };
  assert.deepEqual(lookup({ passed: [...checks, "Package (linux-x86_64)"] }), rebuild);
  assert.deepEqual(lookup({ artifacts: packages.slice(1) }), rebuild);
  assert.deepEqual(lookup({ artifacts: [{ ...packages[0], expired: true }, ...packages.slice(1)] }), rebuild);
});

test("full main push or manual runs can be reused for exactly their SHA", () => {
  for (const event of ["push", "workflow_dispatch"]) {
    assert.deepEqual(lookup({ runs: [{ ...run, event }] }), { ciPassed: true, reuseRunId: "42" });
  }
});
