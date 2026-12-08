#!/usr/bin/env node
// Computes a stable SHA-256 hash of Rust dependency inputs (`Cargo.lock` and
// `apps/desktop/Cargo.toml`) while ignoring workspace package version bumps,
// so release version increments do not invalidate CI build caches.
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { pathToFileURL } from "node:url";

function normalizeNewlines(text) {
  return text.replaceAll("\r\n", "\n");
}

/**
 * Normalizes `Cargo.lock` by replacing `version = "..."` on local/workspace
 * packages (entries without a `source = ...` field) with a fixed placeholder.
 * External crates and all dependency edges stay intact.
 */
export function normalizeCargoLock(content) {
  const normalized = normalizeNewlines(content);
  const parts = normalized.split(/(?=^\[\[package\]\]$)/m);
  return parts
    .map((block) => {
      if (!block.startsWith("[[package]]")) {
        return block;
      }
      if (/^source\s*=/m.test(block)) {
        return block;
      }
      return block.replace(/^version\s*=\s*"[^"]*"/m, 'version = "<workspace>"');
    })
    .join("");
}

/**
 * Normalizes a crate `Cargo.toml` by replacing `[package]`'s `version = "..."`
 * with a fixed placeholder while preserving all dependency/feature sections.
 */
export function normalizePackageManifest(content) {
  const normalized = normalizeNewlines(content);
  const lines = normalized.split("\n");
  let inPackageSection = false;
  let replaced = false;

  for (let i = 0; i < lines.length; i += 1) {
    const trimmed = lines[i].trim();
    if (trimmed.startsWith("[") && !trimmed.startsWith("[[")) {
      inPackageSection = trimmed === "[package]";
      continue;
    }
    if (inPackageSection && !replaced && /^version\s*=\s*"[^"]*"/.test(trimmed)) {
      lines[i] = 'version = "<workspace>"';
      replaced = true;
    }
  }

  return lines.join("\n");
}

/**
 * Computes a SHA-256 hex digest from normalized `Cargo.lock` and desktop
 * `Cargo.toml` contents.
 */
export function computeNshDepsHash(
  lockPath = "Cargo.lock",
  manifestPath = "apps/desktop/Cargo.toml",
) {
  const lock = normalizeCargoLock(readFileSync(resolve(lockPath), "utf8"));
  const manifest = normalizePackageManifest(readFileSync(resolve(manifestPath), "utf8"));
  return createHash("sha256")
    .update("Cargo.lock\0")
    .update(lock)
    .update("\0apps/desktop/Cargo.toml\0")
    .update(manifest)
    .digest("hex");
}

if (process.argv[1] && import.meta.url === pathToFileURL(resolve(process.argv[1])).href) {
  const [lockPath = "Cargo.lock", manifestPath = "apps/desktop/Cargo.toml"] = process.argv.slice(2);
  process.stdout.write(`${computeNshDepsHash(lockPath, manifestPath)}\n`);
}
