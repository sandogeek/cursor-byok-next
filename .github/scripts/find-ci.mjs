import { execFileSync } from "node:child_process";
import { appendFileSync } from "node:fs";
import { resolve } from "node:path";
import { pathToFileURL } from "node:url";
import { platforms } from "./ci-plan.mjs";

// A successful workflow can be docs-only. Verify actual job conclusions,
// including after a partial rerun; a missing/renamed job forces fresh checks.
const checks = ["Repository checks", "Rust (ubuntu-24.04)", "Rust (macos-15)", "Rust (windows-latest)"];

export function findCi(commit, force, api) {
  const result = { ciPassed: false, reuseRunId: "" };
  if (force) return result;
  const { workflow_runs: runs } = api(`workflows/ci.yml/runs?head_sha=${commit}&branch=main&status=success&per_page=10`);
  for (const run of runs) {
    if (run.head_sha !== commit || run.head_branch !== "main" || run.conclusion !== "success" ||
        !["push", "workflow_dispatch"].includes(run.event)) continue;

    const { jobs } = api(`runs/${run.id}/jobs?filter=latest&per_page=100`);
    const passed = new Set(jobs.filter((job) => job.conclusion === "success").map((job) => job.name));
    if (!checks.every((name) => passed.has(name))) continue;
    result.ciPassed = true;
    if (!platforms.every(({ platform }) => passed.has(`Package (${platform})`))) continue;

    const { artifacts } = api(`runs/${run.id}/artifacts?per_page=100`);
    const names = new Set(artifacts.filter((item) => !item.expired).map((item) => item.name));
    if (platforms.every(({ platform }) => names.has(`package-${platform}`))) {
      return { ciPassed: true, reuseRunId: String(run.id) };
    }
  }
  return result;
}

if (process.argv[1] && import.meta.url === pathToFileURL(resolve(process.argv[1])).href) {
  const { COMMIT, FORCE_REBUILD, GITHUB_REPOSITORY, GITHUB_OUTPUT } = process.env;
  const { ciPassed, reuseRunId } = findCi(COMMIT, FORCE_REBUILD === "true", (path) =>
    JSON.parse(execFileSync("gh", ["api", `repos/${GITHUB_REPOSITORY}/actions/${path}`], { encoding: "utf8" })),
  );
  console.log(`Checks: ${ciPassed ? "passed" : "run again"}; packages: ${reuseRunId || "build all"}`);
  appendFileSync(GITHUB_OUTPUT, `ci_passed=${ciPassed}\nreuse_run_id=${reuseRunId}\n`);
}
