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
  const outfile = join(outDir, "reconciler.test.cjs");
  await build({
    entryPoints: [join(here, "reconciler.test.tsx")],
    outfile,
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
  });

  const result = spawnSync(process.execPath, ["--test", outfile], {
    stdio: "inherit",
    env: { ...process.env, PLUGIN_UI_PKG_ROOT: pkgRoot },
  });
  process.exitCode = result.status ?? 1;
} finally {
  rmSync(outDir, { recursive: true, force: true });
}
