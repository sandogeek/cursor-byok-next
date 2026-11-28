import { build } from "esbuild";
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { mkdirSync, mkdtempSync, readdirSync, readFileSync, renameSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, relative, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const DEFAULT_ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "../..");

export function sha256Hex(bytes) {
  return createHash("sha256").update(bytes).digest("hex");
}

export function collectUiInputs(uiDir) {
  const inputs = {};
  function walk(current) {
    const entries = readdirSync(current, { withFileTypes: true })
      .sort((a, b) => a.name.localeCompare(b.name));
    for (const entry of entries) {
      if (
        entry.name === "dist"
        || entry.name === ".nsh"
        || entry.name === ".DS_Store"
        || entry.name === "node_modules"
      ) {
        continue;
      }
      const full = join(current, entry.name);
      if (entry.isDirectory()) {
        walk(full);
      } else if (entry.isFile()) {
        const rel = relative(uiDir, full).replaceAll("\\", "/");
        inputs[rel] = sha256Hex(readFileSync(full));
      }
    }
  }
  walk(uiDir);
  return Object.fromEntries(Object.entries(inputs).sort(([a], [b]) => a.localeCompare(b)));
}

export function collectSdkInputs(sdkSrcDir) {
  const inputs = {};
  function walk(current) {
    const entries = readdirSync(current, { withFileTypes: true })
      .sort((a, b) => a.name.localeCompare(b.name));
    for (const entry of entries) {
      if (entry.name === ".DS_Store") continue;
      const full = join(current, entry.name);
      if (entry.isDirectory()) {
        walk(full);
      } else if (entry.isFile()) {
        const rel = `plugin-ui/${relative(sdkSrcDir, full).replaceAll("\\", "/")}`;
        inputs[rel] = sha256Hex(readFileSync(full));
      }
    }
  }
  walk(sdkSrcDir);
  return Object.fromEntries(Object.entries(inputs).sort(([a], [b]) => a.localeCompare(b)));
}

export function buildReceipt({ bundleSha256, inputs }) {
  return {
    schema: 1,
    bundler: "esbuild",
    release: true,
    bundlePath: "dist/bundle.js",
    bundleSha256,
    inputs,
  };
}

export function mergeRecordedHashes(existingHistory, version, newHashes) {
  if (Object.hasOwn(existingHistory, version)) {
    throw new Error(
      `hashes.json already has an entry for version ${version}; refusing to overwrite shipped history`,
    );
  }
  const sortedHashes = Object.fromEntries(
    Object.entries(newHashes).sort(([a], [b]) => a.localeCompare(b)),
  );
  const merged = { ...existingHistory, [version]: sortedHashes };
  return Object.fromEntries(Object.entries(merged).sort(([a], [b]) => a.localeCompare(b)));
}

function writeAtomic(path, content) {
  mkdirSync(dirname(path), { recursive: true });
  const temp = `${path}.tmp-${process.pid}-${Date.now()}`;
  writeFileSync(temp, content);
  renameSync(temp, path);
}

function runPassthrough(cmd, args, cwd, extraEnv = {}) {
  execFileSync(cmd, args, {
    cwd,
    env: { ...process.env, ...extraEnv },
    stdio: "inherit",
  });
}

function cratePaths(root = DEFAULT_ROOT) {
  const crateDir = join(root, "crates/builtin-magpie");
  const sdkDir = join(root, "packages/plugin-ui");
  return {
    root,
    crateDir,
    tscScript: join(root, "node_modules/typescript/bin/tsc"),
    sdkSrcDir: join(sdkDir, "src"),
    sdkTsconfig: join(sdkDir, "tsconfig.json"),
    pluginJson: join(crateDir, "plugin.json"),
    hashesJson: join(crateDir, "hashes.json"),
    magpieTsconfig: join(crateDir, "magpie/tsconfig.json"),
    uiDir: join(crateDir, "ui"),
    uiTsconfig: join(crateDir, "ui/tsconfig.json"),
    uiBundle: join(crateDir, "ui/dist/bundle.js"),
    uiReceipt: join(crateDir, "ui/dist/build-receipt.json"),
  };
}

export async function buildBuiltinMagpie(root = DEFAULT_ROOT) {
  const paths = cratePaths(root);
  const pluginVersion = JSON.parse(readFileSync(paths.pluginJson, "utf8")).version;

  console.log("[builtin-magpie] checking @cursor-byok/plugin-ui SDK...");
  runPassthrough(process.execPath, [paths.tscScript, "-p", paths.sdkTsconfig, "--noEmit"], paths.root);

  console.log("[builtin-magpie] checking UI TSX...");
  runPassthrough(process.execPath, [paths.tscScript, "-p", paths.uiTsconfig, "--noEmit"], paths.root);

  console.log("[builtin-magpie] checking backend TS...");
  runPassthrough(process.execPath, [paths.tscScript, "-p", paths.magpieTsconfig, "--noEmit"], paths.root);

  console.log("[builtin-magpie] building UI release bundle...");
  mkdirSync(dirname(paths.uiBundle), { recursive: true });
  await build({
    entryPoints: [join(paths.uiDir, "App.tsx")],
    outfile: paths.uiBundle,
    bundle: true,
    format: "esm",
    platform: "neutral",
    target: "es2022",
    minify: true,
    jsx: "automatic",
    jsxImportSource: "@cursor-byok/plugin-ui",
    define: {
      "process.env.NODE_ENV": '"production"',
    },
    alias: {
      "@cursor-byok/plugin-ui": join(paths.sdkSrcDir, "index.ts"),
      "@cursor-byok/plugin-ui/jsx-runtime": join(paths.sdkSrcDir, "jsx-runtime.ts"),
      "@cursor-byok/plugin-ui/jsx-dev-runtime": join(paths.sdkSrcDir, "jsx-dev-runtime.ts"),
    },
  });

  const bundleBytes = readFileSync(paths.uiBundle);
  const bundleText = bundleBytes.toString("utf8");
  if (bundleText.includes("jsxDEV") || /from\s+["']nsh/.test(bundleText)) {
    throw new Error("expected clean production declarative UI bundle");
  }

  const inputs = {
    ...collectUiInputs(paths.uiDir),
    ...collectSdkInputs(paths.sdkSrcDir),
  };
  const receipt = buildReceipt({
    bundleSha256: sha256Hex(bundleBytes),
    inputs: Object.fromEntries(Object.entries(inputs).sort(([a], [b]) => a.localeCompare(b))),
  });
  writeAtomic(paths.uiReceipt, `${JSON.stringify(receipt, null, 2)}\n`);
  console.log(
    `[builtin-magpie] built v${pluginVersion} UI release bundle (${bundleBytes.length} B, sha256 ${receipt.bundleSha256.slice(0, 12)}…)`,
  );
  return receipt;
}

export function verifyBuiltinMagpie(root = DEFAULT_ROOT, archivePath = null) {
  const paths = cratePaths(root);
  const extraEnv = archivePath ? { BUILTIN_MAGPIE_VERIFY_ARCHIVE: resolve(archivePath) } : {};
  console.log("[builtin-magpie] verifying archive against committed hashes.json...");
  runPassthrough(
    "cargo",
    [
      "test",
      "--locked",
      "-p",
      "builtin-magpie",
      "--test",
      "compile",
      "--",
      "--ignored",
      "--exact",
      "verify_bundled_archive_against_committed_hashes",
    ],
    paths.root,
    extraEnv,
  );
}

export async function recordBuiltinMagpieHashes(root = DEFAULT_ROOT) {
  const paths = cratePaths(root);
  await buildBuiltinMagpie(root);

  const scratch = mkdtempSync(join(tmpdir(), "builtin-magpie-record-"));
  const dumpPath = join(scratch, "hashes.json");
  try {
    runPassthrough(
      "cargo",
      [
        "test",
        "--locked",
        "-p",
        "builtin-magpie",
        "--test",
        "compile",
        "--",
        "--ignored",
        "--exact",
        "dump_current_archive_hashes",
      ],
      paths.root,
      { BUILTIN_MAGPIE_DUMP_HASHES: dumpPath },
    );
    const { version, hashes } = JSON.parse(readFileSync(dumpPath, "utf8"));
    const existing = JSON.parse(readFileSync(paths.hashesJson, "utf8"));
    const merged = mergeRecordedHashes(existing, version, hashes);
    writeAtomic(paths.hashesJson, `${JSON.stringify(merged, null, 2)}\n`);
    console.log(`[builtin-magpie] recorded hashes for v${version} in crates/builtin-magpie/hashes.json`);
  } finally {
    rmSync(scratch, { recursive: true, force: true });
  }
}

async function main() {
  const [command, ...rest] = process.argv.slice(2);
  if (command === "build" && rest.length === 0) {
    await buildBuiltinMagpie();
    return;
  }
  if (command === "verify") {
    let archivePath = null;
    if (rest.length === 2 && rest[0] === "--archive") {
      archivePath = rest[1];
    } else if (rest.length !== 0) {
      throw new Error("usage: builtin-magpie.mjs verify [--archive <path>]");
    }
    verifyBuiltinMagpie(DEFAULT_ROOT, archivePath);
    return;
  }
  if (command === "record" && rest.length === 0) {
    await recordBuiltinMagpieHashes();
    return;
  }
  throw new Error("usage: builtin-magpie.mjs <build|verify|record>");
}

if (process.argv[1] && import.meta.url === pathToFileURL(resolve(process.argv[1])).href) {
  main().catch((error) => {
    console.error(error instanceof Error ? error.message : String(error));
    process.exitCode = 1;
  });
}
