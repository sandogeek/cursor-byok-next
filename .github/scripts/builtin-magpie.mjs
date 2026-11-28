import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { mkdtempSync, readdirSync, readFileSync, renameSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, relative, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const DEFAULT_ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "../..");

export function sha256Hex(bytes) {
  return createHash("sha256").update(bytes).digest("hex");
}

export function parseNshVersion(output) {
  const match = String(output).trim().match(/^nsh\s+(\d+\.\d+\.\d+)\b/);
  if (!match) {
    throw new Error(`unexpected \`nsh --version\` output: ${JSON.stringify(output)}`);
  }
  return match[1];
}

export function parseExpectedNshVersion(cargoToml) {
  const match = String(cargoToml).match(/^nsh-core\s*=\s*"=?(\d+\.\d+\.\d+)"/m);
  if (!match) {
    throw new Error("could not read pinned nsh-core version from apps/desktop/Cargo.toml");
  }
  return match[1];
}

export function collectUiInputs(uiDir) {
  const inputs = {};
  function walk(current) {
    const entries = readdirSync(current, { withFileTypes: true })
      .sort((a, b) => a.name.localeCompare(b.name));
    for (const entry of entries) {
      if (entry.name === ".nsh" || entry.name === ".DS_Store") continue;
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

export function buildReceipt({ nshVersion, bundleSha256, inputs }) {
  return {
    schema: 1,
    nshVersion,
    release: true,
    bundlePath: ".nsh/out/bundle.js",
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
  const temp = `${path}.tmp-${process.pid}-${Date.now()}`;
  writeFileSync(temp, content);
  renameSync(temp, path);
}

function run(cmd, args, cwd, extraEnv = {}) {
  return execFileSync(cmd, args, {
    cwd,
    env: { ...process.env, ...extraEnv },
    encoding: "utf8",
    stdio: ["ignore", "pipe", "inherit"],
  });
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
  return {
    root,
    crateDir,
    desktopCargo: join(root, "apps/desktop/Cargo.toml"),
    pluginJson: join(crateDir, "plugin.json"),
    hashesJson: join(crateDir, "hashes.json"),
    magpieTsconfig: join(crateDir, "magpie/tsconfig.json"),
    uiDir: join(crateDir, "ui"),
    uiNshJson: join(crateDir, "ui/nsh.json"),
    uiBundle: join(crateDir, "ui/.nsh/out/bundle.js"),
    uiReceipt: join(crateDir, "ui/.nsh/build-receipt.json"),
  };
}

export function buildBuiltinMagpie(root = DEFAULT_ROOT) {
  const paths = cratePaths(root);
  const expectedNsh = parseExpectedNshVersion(readFileSync(paths.desktopCargo, "utf8"));
  const installedNsh = parseNshVersion(run("nsh", ["--version"], paths.root));
  if (installedNsh !== expectedNsh) {
    throw new Error(
      `installed nsh ${installedNsh} does not match apps/desktop/Cargo.toml (${expectedNsh})`,
    );
  }

  const pluginVersion = JSON.parse(readFileSync(paths.pluginJson, "utf8")).version;
  const uiVersion = JSON.parse(readFileSync(paths.uiNshJson, "utf8")).version;
  if (pluginVersion !== uiVersion) {
    throw new Error(
      `plugin.json version (${pluginVersion}) does not match ui/nsh.json version (${uiVersion})`,
    );
  }

  console.log("[builtin-magpie] checking UI TSX...");
  runPassthrough("nsh", ["check"], paths.uiDir);

  console.log("[builtin-magpie] checking backend TS...");
  runPassthrough("nsh", ["check", paths.uiDir, "--", "-p", paths.magpieTsconfig], paths.root);

  console.log("[builtin-magpie] building UI release bundle...");
  runPassthrough("nsh", ["build", "--release"], paths.uiDir);

  const bundleBytes = readFileSync(paths.uiBundle);
  const bundleText = bundleBytes.toString("utf8");
  if (!bundleText.includes('"development":false') || bundleText.includes('"development":true')) {
    throw new Error("expected UI release bundle to contain development:false");
  }

  const receipt = buildReceipt({
    nshVersion: installedNsh,
    bundleSha256: sha256Hex(bundleBytes),
    inputs: collectUiInputs(paths.uiDir),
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

export function recordBuiltinMagpieHashes(root = DEFAULT_ROOT) {
  const paths = cratePaths(root);
  buildBuiltinMagpie(root);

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

function main() {
  const [command, ...rest] = process.argv.slice(2);
  if (command === "build" && rest.length === 0) {
    buildBuiltinMagpie();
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
    recordBuiltinMagpieHashes();
    return;
  }
  throw new Error("usage: builtin-magpie.mjs <build|verify|record>");
}

if (process.argv[1] && import.meta.url === pathToFileURL(resolve(process.argv[1])).href) {
  try {
    main();
  } catch (error) {
    console.error(error instanceof Error ? error.message : String(error));
    process.exitCode = 1;
  }
}
