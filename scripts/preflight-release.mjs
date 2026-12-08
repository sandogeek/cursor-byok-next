import { spawnSync } from "node:child_process";
import { readdirSync, readFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";

// The local half of the release gate: the same checks CI runs on this host,
// plus the Git conditions a tag needs before it exists. Cross-platform clippy
// and the package builds stay in CI; see apps/desktop/docs/GITHUB_CI.md.
const REPO_ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const APP_ROOT = resolve(REPO_ROOT, "apps/desktop");

const say = (message) => console.log(`\n[preflight] ${message}`);
const pass = (message) => console.log(`[preflight] ok  ${message}`);

function fail(message) {
  console.error(`\n[preflight] FAILED  ${message}`);
  process.exit(1);
}

function capture(command, args) {
  const result = spawnSync(command, args, { cwd: REPO_ROOT, encoding: "utf8" });
  if (result.error) {
    fail(`cannot run ${command}: ${result.error.message}`);
  }
  if (result.status !== 0) {
    fail(`${command} ${args.join(" ")} exited ${result.status}:\n${result.stderr.trim()}`);
  }
  return result.stdout.trim();
}

function run(label, command, args, { cwd = REPO_ROOT, shell = false } = {}) {
  say(label);
  const result = spawnSync(command, args, { cwd, stdio: "inherit", shell });
  if (result.error) {
    fail(`${label}: cannot run ${command}: ${result.error.message}`);
  }
  if (result.status !== 0) {
    fail(`${label} exited ${result.status}`);
  }
}

function requireVersion(actual, expected, tool) {
  if (actual !== expected) {
    fail(`${tool} is ${actual || "unknown"}, but the repository pins ${expected}`);
  }
  pass(`${tool} ${actual}`);
}

const args = process.argv.slice(2);
if (args.length) {
  fail(`usage: npm run preflight   (unexpected arguments: ${args.join(" ")})`);
}

// 1. The Git shape a release tag needs: on main, clean, and a descendant of
// origin/main so the tag's commit is contained in origin/main once pushed.
say("checking the Git state");
capture("git", ["fetch", "--quiet", "origin", "main"]);
const branch = capture("git", ["symbolic-ref", "--short", "HEAD"]);
if (branch !== "main") {
  fail(`releases are tagged on main, but HEAD is on ${branch}`);
}
const dirty = capture("git", ["status", "--porcelain"]);
if (dirty) {
  fail(`the working tree is not clean; commit or stash first:\n${dirty}`);
}
const behind = spawnSync("git", ["merge-base", "--is-ancestor", "origin/main", "HEAD"], {
  cwd: REPO_ROOT,
});
if (behind.status !== 0) {
  fail("HEAD is not a descendant of origin/main; rebase onto origin/main before releasing");
}
pass(`clean main at ${capture("git", ["rev-parse", "--short", "HEAD"])}`);

// 2. One version for the app, the crate, the lockfile, the notes and the tag.
say("checking the release version");
const app = JSON.parse(readFileSync(resolve(APP_ROOT, "nsh.json"), "utf8"));
const version = app.version;
const tag = `v${version}`;
const localTag = spawnSync("git", ["rev-parse", "--verify", "--quiet", `refs/tags/${tag}`], {
  cwd: REPO_ROOT,
});
if (localTag.status === 0) {
  fail(`${tag} already exists locally; bump the version instead of reusing a tag`);
}
if (capture("git", ["ls-remote", "--tags", "origin", tag]) !== "") {
  fail(`${tag} already exists on origin; bump the version instead of reusing a tag`);
}
pass(`${app.name} ${version} build ${app.build}, ${tag} does not exist`);

// 3. The host toolchain must be the pinned one: nsh rewrites `.nsh/rust` and
// Cargo resolves `nsh-*` by these versions, so a local mismatch makes this
// gate prove something CI will not build.
say("checking the host toolchain");
const pinnedNsh = readFileSync(
  resolve(REPO_ROOT, ".github/actions/install-nsh/action.yml"),
  "utf8",
).match(/default: (\d+\.\d+\.\d+)/)?.[1];
const pinnedRust = readFileSync(resolve(REPO_ROOT, "rust-toolchain.toml"), "utf8").match(
  /channel = "([^"]+)"/,
)?.[1];
const localNsh = capture("nsh", ["--version"]).match(/^nsh (\d+\.\d+\.\d+)/)?.[1];
const localRust = capture("rustc", ["--version"]).match(/^rustc (\d+\.\d+\.\d+)/)?.[1];
if (!pinnedNsh || !pinnedRust) {
  fail("cannot read the pinned nsh or Rust version from the repository");
}
requireVersion(localNsh, pinnedNsh, "nsh");
requireVersion(localRust, pinnedRust, "Rust");

// 4. Everything CI's `repository` and `rust` jobs run for this host, in the
// same order, with the same flags.
const scriptTests = readdirSync(resolve(REPO_ROOT, ".github/scripts"))
  .filter((name) => name.endsWith(".test.mjs"))
  .sort()
  .map((name) => `.github/scripts/${name}`);

run("release configuration", "node", [".github/scripts/check-release.mjs", "--tag", tag]);
run("generated desktop icons", "npm", ["run", "icons:check"], { shell: true });
run("icon sync script", "npm", ["run", "icons:test"], { shell: true });
run("release script tests", "node", ["--test", ...scriptTests]);
run("Rust formatting", "cargo", ["fmt", "--all", "--", "--check"]);
run("clippy", "cargo", [
  "clippy",
  "--locked",
  "--workspace",
  "--all-targets",
  "--all-features",
  "--",
  "-D",
  "warnings",
]);
run("module boundaries", "deslop-please", ["--all-features"]);
run("workspace tests", "cargo", [
  "test",
  "--locked",
  "--workspace",
  "--all-targets",
  "--exclude",
  "nsh-app-cursor-byok-next",
]);
run("app check", "nsh", ["check"], { cwd: APP_ROOT });
run("app build", "nsh", ["build"], { cwd: APP_ROOT });
run("app tests", "nsh", ["test"], { cwd: APP_ROOT });

console.log(`
[preflight] PASSED  ${app.name} ${version} at ${capture("git", ["rev-parse", "HEAD"])}

Next, and only after this passes:
  1. git push origin main
  2. wait for CI on that commit to pass
  3. git tag -a ${tag} -m "${app.name} ${version}" && git push origin ${tag}

This gate only proves this host. Linux / Windows clippy and all five package
builds remain CI's: code behind another platform's cfg is never compiled here.
`);