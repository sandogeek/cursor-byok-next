import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { delimiter, join } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { runnerProfileEnv, wrapCargoArgs } from "./package-with-capture.mjs";

const hostCwd = "/tmp/app/.nsh/rust";
const appCwd = "/tmp/app";
const hostManifest = "/tmp/app/.nsh/rust/macos-app/Cargo.toml";
const appManifest = "/tmp/app/apps/desktop/Cargo.toml";

test("the downstream Cargo shim cannot rediscover the capture shim on PATH", {
  skip: process.platform === "win32",
}, () => {
  const dir = mkdtempSync(join(tmpdir(), "capture-shim-test-"));
  try {
    const shimDir = join(dir, "capture");
    const realCargo = join(dir, "cargo");
    writeFileSync(realCargo, '#!/bin/sh\nprintf "%s\\n" "$PATH" "$CARGO" "$@"\n', {
      mode: 0o755,
    });
    const script = fileURLToPath(new URL("./package-with-capture.mjs", import.meta.url));
    const path = `${dir}${delimiter}${process.env.PATH}`;
    const output = execFileSync(process.execPath, [script, "--cargo-shim", "--", "metadata"], {
      cwd: dir,
      encoding: "utf8",
      env: {
        ...process.env,
        PATH: `${shimDir}${delimiter}${path}`,
        PACKAGE_WITH_CAPTURE_CARGO: realCargo,
        PACKAGE_WITH_CAPTURE_SHIM_DIR: shimDir,
      },
    });
    assert.deepEqual(output.trimEnd().split("\n"), [
      path,
      realCargo,
      "metadata",
      "--features",
      "nsh-app-cursor-byok-next/cursor-capture",
    ]);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test("generated host cargo build gets the renamed path-dep feature", () => {
  assert.deepEqual(
    wrapCargoArgs(
      ["build", "--release", "--manifest-path", hostManifest, "--bin", "nsh-app"],
      appCwd,
    ),
    [
      "build",
      "--release",
      "--manifest-path",
      hostManifest,
      "--bin",
      "nsh-app",
      "--features",
      "app_nsh_app_cursor_byok_next/cursor-capture",
    ],
  );
});

test("generated host cargo metadata from its cwd gets the renamed path-dep feature", () => {
  assert.deepEqual(wrapCargoArgs(["metadata", "--format-version", "1"], hostCwd), [
    "metadata",
    "--format-version",
    "1",
    "--features",
    "app_nsh_app_cursor_byok_next/cursor-capture",
  ]);
});

test("relative .nsh/rust cwd uses the renamed path-dep feature", () => {
  assert.deepEqual(wrapCargoArgs(["build", "--release"], "apps/desktop/.nsh/rust/macos-app"), [
    "build",
    "--release",
    "--features",
    "app_nsh_app_cursor_byok_next/cursor-capture",
  ]);
});

test("app crate cargo check gets the package feature", () => {
  assert.deepEqual(
    wrapCargoArgs(["check", "--manifest-path", appManifest, "--all-targets"], appCwd),
    [
      "check",
      "--manifest-path",
      appManifest,
      "--all-targets",
      "--features",
      "nsh-app-cursor-byok-next/cursor-capture",
    ],
  );
});

test("does not inject into cargo fmt", () => {
  assert.deepEqual(wrapCargoArgs(["fmt", "--all"], hostCwd), ["fmt", "--all"]);
});

test("does not duplicate a feature already on the command", () => {
  const args = [
    "build",
    "--manifest-path",
    hostManifest,
    "--features",
    "app_nsh_app_cursor_byok_next/cursor-capture",
  ];
  assert.deepEqual(wrapCargoArgs(args, appCwd), args);
});

test("keeps an existing --features list and adds capture beside it", () => {
  assert.deepEqual(
    wrapCargoArgs(["build", "--features", "js,shader", "--manifest-path", hostManifest], appCwd),
    [
      "build",
      "--features",
      "js,shader",
      "--manifest-path",
      hostManifest,
      "--features",
      "app_nsh_app_cursor_byok_next/cursor-capture",
    ],
  );
});

test("inserts --features before cargo passthrough arguments", () => {
  assert.deepEqual(
    wrapCargoArgs(["run", "--manifest-path", hostManifest, "--", "--help"], appCwd),
    [
      "run",
      "--manifest-path",
      hostManifest,
      "--features",
      "app_nsh_app_cursor_byok_next/cursor-capture",
      "--",
      "--help",
    ],
  );
});

test("skips +toolchain and flags that take a value before the subcommand", () => {
  assert.deepEqual(
    wrapCargoArgs(
      ["+nightly", "--config", "build.jobs=1", "build", "--manifest-path", hostManifest],
      appCwd,
    ),
    [
      "+nightly",
      "--config",
      "build.jobs=1",
      "build",
      "--manifest-path",
      hostManifest,
      "--features",
      "app_nsh_app_cursor_byok_next/cursor-capture",
    ],
  );
});

test("runnerProfileEnv disables fat LTO by default and honors caller overrides", () => {
  assert.deepEqual(runnerProfileEnv({}), {
    CARGO_PROFILE_RUNNER_LTO: "false",
    CARGO_PROFILE_RUNNER_CODEGEN_UNITS: "16",
  });
  assert.deepEqual(
    runnerProfileEnv({
      CARGO_PROFILE_RUNNER_LTO: "thin",
      CARGO_PROFILE_RUNNER_CODEGEN_UNITS: "8",
    }),
    {
      CARGO_PROFILE_RUNNER_LTO: "thin",
      CARGO_PROFILE_RUNNER_CODEGEN_UNITS: "8",
    },
  );
});
