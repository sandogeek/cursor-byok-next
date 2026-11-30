import { build } from "esbuild";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { spawnSync } from "node:child_process";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const pkgRoot = resolve(here, "..");
const outDir = mkdtempSync(join(tmpdir(), "plugin-ui-test-"));

try {
  const shared = {
    bundle: true,
    format: "cjs",
    platform: "node",
    target: "node22",
    jsx: "automatic",
    jsxImportSource: "@cursor-byok/plugin-ui",
    alias: {
      "@cursor-byok/plugin-ui": join(pkgRoot, "src/index.ts"),
      "@cursor-byok/plugin-ui/jsx-runtime": join(pkgRoot, "src/jsx-runtime.ts"),
      "@cursor-byok/plugin-ui/jsx-dev-runtime": join(pkgRoot, "src/jsx-dev-runtime.ts"),
    },
    external: ["node:*"],
  };

  const targets = [
    ["bridge.test.ts", join(outDir, "bridge.test.cjs")],
    ["reconciler.test.tsx", join(outDir, "reconciler.test.cjs")],
  ];
  for (const [entry, outfile] of targets) {
    await build({ ...shared, entryPoints: [join(here, entry)], outfile });
  }

  const result = spawnSync(
    process.execPath,
    ["--test", join(outDir, "bridge.test.cjs"), join(outDir, "reconciler.test.cjs")],
    {
      stdio: "inherit",
      env: { ...process.env, PLUGIN_UI_PKG_ROOT: pkgRoot },
    },
  );
  process.exitCode = result.status ?? 1;
} finally {
  rmSync(outDir, { recursive: true, force: true });
}
