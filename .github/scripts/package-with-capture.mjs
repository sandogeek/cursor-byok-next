#!/usr/bin/env node
// Packages the app with `cursor-capture` compiled in, for debugging the proxy.
//
// nsh 0.7.2 has no switch for the app crate's own Cargo features: `nsh.json`
// `"features"` names only the platform crates' native parts, and the generated
// host manifests under `.nsh/rust/` are rewritten on every build, so a
// dependency line edited there is lost. The feature therefore goes through
// `[features] default` for the length of one package run, and the manifest is
// restored byte for byte afterwards, whatever the outcome.
import { execFileSync } from "node:child_process";
import { existsSync, readFileSync, readdirSync, renameSync, writeFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "../..");
const FEATURE = "cursor-capture";
const DEFAULT_LINE = "default = []";
const CAPTURE_LINE = `default = ["${FEATURE}"]`;
// Strings only the feature compiles in, proving the package carries it.
const MARKERS = ["__debuger__", "cursor-proxy-debugger"];

function writeAtomic(path, text) {
  const temp = `${path}.tmp`;
  writeFileSync(temp, text);
  renameSync(temp, path);
}

function run(command, args, cwd) {
  execFileSync(command, args, { cwd, stdio: "inherit" });
}

function withFeature(toml) {
  if (toml.includes(CAPTURE_LINE)) {
    return { toml, changed: false };
  }
  if (!toml.includes(DEFAULT_LINE)) {
    throw new Error(
      `apps/desktop/Cargo.toml has no \`${DEFAULT_LINE}\` line to switch for the run`,
    );
  }
  return { toml: toml.replace(DEFAULT_LINE, CAPTURE_LINE), changed: true };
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

export function packageWithCapture(root = ROOT, target = "macos") {
  const appDir = join(root, "apps/desktop");
  const manifest = join(appDir, "Cargo.toml");
  const original = readFileSync(manifest, "utf8");
  const { toml, changed } = withFeature(original);
  const name = JSON.parse(readFileSync(join(appDir, "nsh.json"), "utf8")).name;
  const outDir = join(appDir, ".nsh", `out-${FEATURE.replaceAll("-", "")}`);

  try {
    if (changed) {
      console.log(`[package-with-capture] ${CAPTURE_LINE} for this run only`);
      writeAtomic(manifest, toml);
    }
    console.log("[package-with-capture] building the built-in Magpie bundle...");
    run(process.execPath, [".github/scripts/builtin-magpie.mjs", "build"], root);
    console.log(`[package-with-capture] packaging for ${target} into ${outDir}...`);
    run("nsh", ["package", "--target", target, "-o", outDir], appDir);
  } finally {
    if (changed) {
      writeAtomic(manifest, original);
      console.log("[package-with-capture] restored apps/desktop/Cargo.toml");
    }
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
  const [target = "macos"] = process.argv.slice(2);
  try {
    packageWithCapture(ROOT, target);
  } catch (error) {
    console.error(error instanceof Error ? error.message : String(error));
    process.exitCode = 1;
  }
}