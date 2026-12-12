import { execFileSync } from "node:child_process";
import { appendFileSync } from "node:fs";
import { resolve } from "node:path";
import { pathToFileURL } from "node:url";
import { archiveName } from "./check-updater-manifest.mjs";

export const platforms = [
  { platform: "macos-aarch64", target: "macos", os: "macos-15", arch: "arm64", label: "macOS Apple Silicon (arm64)" },
  { platform: "macos-x86_64", target: "macos", os: "macos-15", arch: "x86_64", rust_target: "x86_64-apple-darwin", label: "macOS Intel (x86_64)" },
  { platform: "windows-x86_64", target: "windows", os: "windows-latest", label: "Windows x64" },
  { platform: "linux-x86_64", target: "linux", os: "ubuntu-24.04", label: "Linux x86_64" },
  { platform: "linux-aarch64", target: "linux", os: "ubuntu-24.04-arm", label: "Linux arm64" },
];

export function scopeFor(files) {
  if (!files.length) return "full";
  if (files.every((file) => /^(?:[^/]+|(?:docs|apps\/desktop\/docs|\.github\/release-notes)\/.+)\.md$/.test(file))) {
    return "docs";
  }
  const buildInput = /^(?:\.github\/(?:workflows|actions|scripts)\/|\.cargo\/|rust-toolchain\.toml$|apps\/desktop\/nsh\.json$)|(?:^|\/)(?:Cargo\.(?:toml|lock)|build\.rs)$/;
  return files.some((file) => buildInput.test(file)) ? "full" : "smoke";
}

export function plan(scope) {
  const matrix = platforms.filter(({ platform }) =>
    scope === "full" || (scope === "smoke" && platform === "linux-x86_64"),
  );
  return { scope, matrix };
}

// A PR checkout is the merge result. Compare it to the PR base, not the last
// commit on the topic branch. For pushes include every commit in the push.
export function selectScope({ SKIP_PACKAGE, BASE_SHA }) {
  if (SKIP_PACKAGE === "true") return "checks";
  if (!BASE_SHA || /^0+$/.test(BASE_SHA)) return "full";
  try {
    const diff = execFileSync("git", ["diff", "--name-only", "--no-renames", "-z", BASE_SHA, "HEAD", "--"], { encoding: "utf8" });
    return scopeFor(diff.split("\0").filter(Boolean));
  } catch {
    // A force push may leave the base unreachable. Never infer docs-only.
    console.warn("Cannot compare the base commit; building all platforms");
    return "full";
  }
}

export function downloadRows(repository, version) {
  const url = `https://github.com/${repository}/releases/download/v${version}`;
  return platforms.map(({ platform, label }) => {
    const file = archiveName({ name: "Cursor-BYOK-Next", version, platform });
    return `| ${label} | [Download](${url}/${file}) |`;
  }).join("\n");
}

if (process.argv[1] && import.meta.url === pathToFileURL(resolve(process.argv[1])).href) {
  const names = platforms.map(({ platform }) => platform).join(",");
  if (process.argv[2] === "--downloads") {
    console.log(downloadRows(process.env.GITHUB_REPOSITORY, process.env.VERSION));
  } else if (process.argv[2] === "--platforms") {
    console.log(names);
  } else {
    const { scope, matrix } = plan(selectScope(process.env));
    appendFileSync(process.env.GITHUB_OUTPUT, `scope=${scope}\nmatrix=${JSON.stringify(matrix)}\nplatforms=${names}\n`);
    const summary = `CI: ${scope} · ${matrix.length} package(s)`;
    console.log(summary);
    if (process.env.GITHUB_STEP_SUMMARY) appendFileSync(process.env.GITHUB_STEP_SUMMARY, `${summary}\n`);
  }
}
