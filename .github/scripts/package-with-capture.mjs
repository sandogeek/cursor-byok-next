#!/usr/bin/env node
// Packages the app with `cursor-capture` compiled in, for debugging the proxy.
//
// nsh 0.7.2 has no switch for the app crate's own Cargo features: `nsh.json`
// `"features"` names only the platform crates' native parts, and the generated
// host manifests under `.nsh/rust/` are rewritten on every build, so a
// dependency line edited there is lost. Editing `[features] default` in
// `apps/desktop/Cargo.toml` for the run also leaves the file dirty when the
// process is killed before `finally`. Instead, `nsh package` sees a `cargo` on
// PATH that adds `--features` for this process only.
import { execFileSync, spawnSync } from "node:child_process";
import {
  chmodSync,
  existsSync,
  mkdtempSync,
  readFileSync,
  readdirSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { basename, delimiter, dirname, join, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "../..");
const FEATURE = "cursor-capture";
const APP_PACKAGE = "nsh-app-cursor-byok-next";
const HOST_DEP = "app_nsh_app_cursor_byok_next";
const MARKERS = ["__debuger__", "cursor-proxy-debugger"];
const INJECT_SUBCOMMANDS = new Set([
  "build",
  "check",
  "clippy",
  "doc",
  "metadata",
  "run",
  "rustc",
  "test",
  "tree",
]);
const VALUE_FLAGS = new Set([
  "--bin",
  "--color",
  "--config",
  "--example",
  "--explain",
  "--features",
  "--manifest-path",
  "--message-format",
  "--out-dir",
  "--package",
  "--profile",
  "--target",
  "--target-dir",
  "-C",
  "-F",
  "-Z",
  "-p",
]);

function run(command, args, cwd, env = process.env) {
  execFileSync(command, args, { cwd, env, stdio: "inherit" });
}

function cargoSubcommand(args) {
  for (let i = 0; i < args.length; i += 1) {
    const arg = args[i];
    if (arg.startsWith("+")) {
      continue;
    }
    if (arg.startsWith("-")) {
      const name = arg.split("=")[0];
      if (VALUE_FLAGS.has(name) && !arg.includes("=")) {
        i += 1;
      }
      continue;
    }
    return arg;
  }
  return null;
}

function usesGeneratedHost(args, cwd) {
  return [cwd, ...args].join("\0").replaceAll("\\", "/").includes(".nsh/rust");
}

function featureFlag(args, cwd) {
  return usesGeneratedHost(args, cwd)
    ? `${HOST_DEP}/${FEATURE}`
    : `${APP_PACKAGE}/${FEATURE}`;
}

function alreadyEnabled(args, feature) {
  for (let i = 0; i < args.length; i += 1) {
    const arg = args[i];
    let value;
    if (arg.startsWith("--features=")) {
      value = arg.slice("--features=".length);
    } else if (arg === "--features") {
      value = args[i + 1];
    } else {
      continue;
    }
    if (
      (value ?? "")
        .split(",")
        .map((item) => item.trim())
        .includes(feature)
    ) {
      return true;
    }
  }
  return false;
}

export function wrapCargoArgs(args, cwd = process.cwd()) {
  if (!INJECT_SUBCOMMANDS.has(cargoSubcommand(args))) {
    return args;
  }
  const feature = featureFlag(args, cwd);
  if (alreadyEnabled(args, feature)) {
    return args;
  }
  const extra = ["--features", feature];
  const passthrough = args.indexOf("--");
  if (passthrough >= 0) {
    return [...args.slice(0, passthrough), ...extra, ...args.slice(passthrough)];
  }
  return [...args, ...extra];
}

function resolveRealCargo() {
  const pinned = process.env.PACKAGE_WITH_CAPTURE_CARGO;
  if (pinned) {
    return pinned;
  }
  const fromEnv = process.env.CARGO;
  if (fromEnv && existsSync(fromEnv) && basename(fromEnv).startsWith("cargo")) {
    return fromEnv;
  }
  for (const dir of (process.env.PATH ?? "").split(delimiter)) {
    const candidate = join(
      dir,
      process.platform === "win32" ? "cargo.exe" : "cargo",
    );
    if (existsSync(candidate)) {
      return candidate;
    }
  }
  throw new Error("cargo is not on PATH; nsh package needs it");
}

function writeCargoShim(dir) {
  const shim = join(dir, process.platform === "win32" ? "cargo.cmd" : "cargo");
  if (process.platform === "win32") {
    writeFileSync(
      shim,
      `@echo off\r\n"${process.execPath}" "%PACKAGE_WITH_CAPTURE_MODULE%" --cargo-shim -- %*\r\n`,
    );
  } else {
    writeFileSync(
      shim,
      `#!/bin/sh\nexec "$PACKAGE_WITH_CAPTURE_NODE" "$PACKAGE_WITH_CAPTURE_MODULE" --cargo-shim -- "$@"\n`,
    );
    chmodSync(shim, 0o755);
  }
  return shim;
}

function runCargoShim(args) {
  const realCargo = process.env.PACKAGE_WITH_CAPTURE_CARGO;
  if (!realCargo) {
    throw new Error("PACKAGE_WITH_CAPTURE_CARGO is missing; the cargo wrapper cannot recurse");
  }
  // Cargo may itself be a PATH-based shim (e.g. mbx). Let it look up its
  // delegate without finding this feature-injecting wrapper again.
  const path = (process.env.PATH ?? "")
    .split(delimiter)
    .filter((dir) => dir !== process.env.PACKAGE_WITH_CAPTURE_SHIM_DIR)
    .join(delimiter);
  const result = spawnSync(realCargo, wrapCargoArgs(args, process.cwd()), {
    stdio: "inherit",
    env: { ...process.env, PATH: path, CARGO: realCargo },
  });
  if (result.error) {
    throw result.error;
  }
  if (result.signal) {
    process.exit(1);
  }
  process.exit(result.status ?? 1);
}

function appBinary(outDir, name) {
  const macos = join(outDir, `${name}.app`, "Contents", "MacOS");
  if (!existsSync(macos)) {
    throw new Error(`expected ${name}.app in ${outDir}; this script packages macOS only`);
  }
  const files = readdirSync(macos);
  if (files.length !== 1) {
    throw new Error(`expected one executable in ${macos}, found ${files.join(", ")}`);
  }
  return join(macos, files[0]);
}

export function runnerProfileEnv(baseEnv = process.env) {
  // Local debug packages do not need nsh's fat-LTO release profile: disabling
  // LTO and enabling parallel codegen avoids the 4–5 min single-threaded link
  // while leaving CI's release builds untouched. Explicit env overrides win.
  return {
    CARGO_PROFILE_RUNNER_LTO: baseEnv.CARGO_PROFILE_RUNNER_LTO ?? "false",
    CARGO_PROFILE_RUNNER_CODEGEN_UNITS: baseEnv.CARGO_PROFILE_RUNNER_CODEGEN_UNITS ?? "16",
  };
}

export function packageWithCapture(root = ROOT, target = "macos") {
  const appDir = join(root, "apps/desktop");
  const name = JSON.parse(readFileSync(join(appDir, "nsh.json"), "utf8")).name;
  const outDir = join(appDir, ".nsh", `out-${FEATURE.replaceAll("-", "")}`);
  const shimDir = mkdtempSync(join(tmpdir(), "nsh-capture-cargo-"));
  const realCargo = resolveRealCargo();
  const shim = writeCargoShim(shimDir);
  const env = {
    ...process.env,
    ...runnerProfileEnv(process.env),
    PATH: `${shimDir}${delimiter}${process.env.PATH ?? ""}`,
    CARGO: shim,
    PACKAGE_WITH_CAPTURE_CARGO: realCargo,
    PACKAGE_WITH_CAPTURE_SHIM_DIR: shimDir,
    PACKAGE_WITH_CAPTURE_NODE: process.execPath,
    PACKAGE_WITH_CAPTURE_MODULE: fileURLToPath(import.meta.url),
  };

  try {
    console.log(
      `[package-with-capture] packaging for ${target} into ${outDir} with --features ${HOST_DEP}/${FEATURE}...`,
    );
    run("nsh", ["package", "--target", target, "-o", outDir], appDir, env);
  } finally {
    rmSync(shimDir, { recursive: true, force: true });
  }

  const binary = readFileSync(appBinary(outDir, name));
  for (const marker of MARKERS) {
    if (!binary.includes(marker)) {
      throw new Error(`the packaged ${name}.app has no \`${marker}\`: ${FEATURE} is not in it`);
    }
  }
  console.log(`[package-with-capture] ${name}.app carries ${FEATURE}; it is in ${outDir}`);
  return outDir;
}

if (process.argv[1] && import.meta.url === pathToFileURL(resolve(process.argv[1])).href) {
  try {
    if (process.argv[2] === "--cargo-shim") {
      const separator = process.argv.indexOf("--", 2);
      runCargoShim(separator >= 0 ? process.argv.slice(separator + 1) : process.argv.slice(3));
    } else {
      const [target = "macos"] = process.argv.slice(2);
      packageWithCapture(ROOT, target);
    }
  } catch (error) {
    console.error(error instanceof Error ? error.message : String(error));
    process.exitCode = 1;
  }
}
