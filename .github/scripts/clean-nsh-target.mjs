#!/usr/bin/env node
// Prunes Cargo artifacts in `apps/desktop/target` before saving GitHub Actions
// cache so external dependencies stay cached while workspace crates, generated
// nsh wrapper crates, binaries, PDBs and incremental state are stripped.
import { existsSync, readdirSync, rmSync } from "node:fs";
import { join, resolve } from "node:path";
import { pathToFileURL } from "node:url";

const PROFILE_DIRS = new Set(["deps", "build", ".fingerprint"]);

const OWN_CRATE_PREFIXES = [
  "nsh_app_cursor_byok_next",
  "nsh_app_nsh_app_cursor_byok_next",
  "app_nsh_app_cursor_byok_next",
  "cursor_capture",
  "cursor_protocol_extractor",
];

function isOwnCrateArtifact(entryName) {
  const normalized = entryName
    .replace(/^lib/, "")
    .replaceAll("-", "_")
    .toLowerCase();
  return OWN_CRATE_PREFIXES.some(
    (prefix) =>
      normalized === prefix ||
      normalized.startsWith(`${prefix}_`) ||
      normalized.startsWith(`${prefix}.`),
  );
}

function removeEntry(fullPath, stats) {
  rmSync(fullPath, { recursive: true, force: true });
  stats.removed += 1;
}

function pruneNestedPdbs(dirPath, stats) {
  for (const entry of readdirSync(dirPath, { withFileTypes: true })) {
    const fullPath = join(dirPath, entry.name);
    if (entry.isDirectory()) {
      pruneNestedPdbs(fullPath, stats);
    } else if (entry.name.toLowerCase().endsWith(".pdb")) {
      removeEntry(fullPath, stats);
    }
  }
}

function cleanArtifactSubdir(dirPath, subdirName, stats) {
  for (const entry of readdirSync(dirPath, { withFileTypes: true })) {
    const fullPath = join(dirPath, entry.name);
    if ((subdirName === "deps" && entry.name.toLowerCase().endsWith(".pdb")) || isOwnCrateArtifact(entry.name)) {
      removeEntry(fullPath, stats);
    } else {
      if (subdirName === "build" && entry.isDirectory()) {
        pruneNestedPdbs(fullPath, stats);
      }
      stats.kept += 1;
    }
  }
}

function cleanProfileDir(profileDir, stats) {
  for (const entry of readdirSync(profileDir, { withFileTypes: true })) {
    const fullPath = join(profileDir, entry.name);
    if (!entry.isDirectory() || !PROFILE_DIRS.has(entry.name)) {
      removeEntry(fullPath, stats);
      continue;
    }
    cleanArtifactSubdir(fullPath, entry.name, stats);
  }
}

function isProfileDir(entries) {
  return entries.some((entry) => entry.isDirectory() && PROFILE_DIRS.has(entry.name));
}

function walkTargetDir(dirPath, stats) {
  const entries = readdirSync(dirPath, { withFileTypes: true });
  if (isProfileDir(entries)) {
    cleanProfileDir(dirPath, stats);
    return;
  }
  for (const entry of entries) {
    const fullPath = join(dirPath, entry.name);
    if (entry.isDirectory()) {
      walkTargetDir(fullPath, stats);
    } else if (entry.name !== "CACHEDIR.TAG") {
      removeEntry(fullPath, stats);
    }
  }
}

/**
 * Prunes workspace crates, generated host binaries, and debug symbols from
 * `targetDir` while keeping external dependency artifacts intact.
 */
export function cleanNshTarget(targetDir = "apps/desktop/target") {
  const resolved = resolve(targetDir);
  const stats = { targetDir: resolved, exists: false, removed: 0, kept: 0 };
  if (!existsSync(resolved)) {
    return stats;
  }
  stats.exists = true;
  walkTargetDir(resolved, stats);
  return stats;
}

if (process.argv[1] && import.meta.url === pathToFileURL(resolve(process.argv[1])).href) {
  const targetArg = process.argv[2] ?? "apps/desktop/target";
  const stats = cleanNshTarget(targetArg);
  if (!stats.exists) {
    console.log(`[clean-nsh-target] ${stats.targetDir} does not exist; nothing to prune`);
  } else {
    console.log(
      `[clean-nsh-target] pruned ${stats.removed} entries, kept ${stats.kept} external entries in ${stats.targetDir}`,
    );
  }
}
