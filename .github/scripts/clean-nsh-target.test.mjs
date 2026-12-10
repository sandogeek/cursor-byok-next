import assert from "node:assert/strict";
import { existsSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { cleanNshTarget } from "./clean-nsh-target.mjs";

function touch(path, content = "x") {
  mkdirSync(join(path, ".."), { recursive: true });
  writeFileSync(path, content);
}

test("missing target directory is a clean no-op", () => {
  const missing = join(tmpdir(), `nsh-clean-missing-${Date.now()}`);
  const stats = cleanNshTarget(missing);
  assert.equal(stats.exists, false);
  assert.equal(stats.removed, 0);
  assert.equal(stats.kept, 0);
});

test("prunes workspace/generated artifacts and keeps external dependency caches", () => {
  const root = mkdtempSync(join(tmpdir(), "nsh-clean-target-"));
  try {
    touch(join(root, "CACHEDIR.TAG"), "Signature: 8a477f597d28d172789f06886806bc55");
    touch(join(root, ".rustc_info.json"), "{}");

    const profiles = [
      join(root, "release"),
      join(root, "debug"),
      join(root, "x86_64-apple-darwin", "release"),
    ];

    for (const profile of profiles) {
      // Non-artifact entries inside a profile directory must be deleted.
      touch(join(profile, ".cargo-lock"));
      touch(join(profile, "nsh-app-nsh-app-cursor-byok-next-macos-app"));
      touch(join(profile, "app.d"));
      touch(join(profile, "app.pdb"));
      touch(join(profile, "incremental", "item", "dep.bin"));
      touch(join(profile, "examples", "demo"));

      // Own workspace & generated wrapper crates must be deleted across deps/build/.fingerprint.
      for (const sub of ["deps", "build", ".fingerprint"]) {
        touch(join(profile, sub, "nsh_app_cursor_byok_next-abc123.rlib"));
        touch(join(profile, sub, "libnsh_app_cursor_byok_next-abc123.rmeta"));
        touch(join(profile, sub, "nsh-app-nsh-app-cursor-byok-next-linux-app-def456"));
        touch(join(profile, sub, "app_nsh_app_cursor_byok_next-123456.d"));
        touch(join(profile, sub, "cursor_capture-999.rlib"));
        touch(join(profile, sub, "cursor-protocol-extractor-888"));
        touch(join(profile, sub, "nsh_app_cursor_byok_next.d"));
      }
      touch(join(profile, "deps", "tokio-12345.pdb"));
      touch(join(profile, "build", "nsh_core", "aaaa1111", "out", "nsh_core.rlib"));
      touch(join(profile, "build", "nsh_core", "aaaa1111", "out", "nsh_core.pdb"));

      // External dependencies (including similarly prefixed nsh-* crates) must be preserved.
      for (const sub of ["deps", "build", ".fingerprint"]) {
        touch(join(profile, sub, "nsh_core-aaaa1111.rlib"));
        touch(join(profile, sub, "libnsh_macos_app-bbbb2222.rmeta"));
        touch(join(profile, sub, "nsh_base-cccc3333.d"));
        touch(join(profile, sub, "aws_lc_sys-dddd4444.rlib"));
        touch(join(profile, sub, "quickjs_jit_sys-eeee5555.rlib"));
      }
    }

    const stats = cleanNshTarget(root);
    assert.equal(stats.exists, true);
    assert.equal(stats.kept, profiles.length * (3 * 5 + 1));
    assert.ok(stats.removed > 0);
    assert.equal(existsSync(join(root, "CACHEDIR.TAG")), true);
    assert.equal(existsSync(join(root, ".rustc_info.json")), false);

    for (const profile of profiles) {
      assert.equal(existsSync(join(profile, "incremental")), false);
      assert.equal(existsSync(join(profile, "examples")), false);
      assert.equal(existsSync(join(profile, ".cargo-lock")), false);
      assert.equal(existsSync(join(profile, "nsh-app-nsh-app-cursor-byok-next-macos-app")), false);
      assert.equal(existsSync(join(profile, "deps", "tokio-12345.pdb")), false);
      assert.equal(existsSync(join(profile, "build", "nsh_core", "aaaa1111", "out", "nsh_core.pdb")), false);
      assert.equal(existsSync(join(profile, "build", "nsh_core", "aaaa1111", "out", "nsh_core.rlib")), true);

      for (const sub of ["deps", "build", ".fingerprint"]) {
        assert.equal(existsSync(join(profile, sub, "nsh_app_cursor_byok_next-abc123.rlib")), false);
        assert.equal(existsSync(join(profile, sub, "libnsh_app_cursor_byok_next-abc123.rmeta")), false);
        assert.equal(existsSync(join(profile, sub, "nsh-app-nsh-app-cursor-byok-next-linux-app-def456")), false);
        assert.equal(existsSync(join(profile, sub, "app_nsh_app_cursor_byok_next-123456.d")), false);
        assert.equal(existsSync(join(profile, sub, "cursor_capture-999.rlib")), false);
        assert.equal(existsSync(join(profile, sub, "cursor-protocol-extractor-888")), false);
        assert.equal(existsSync(join(profile, sub, "nsh_app_cursor_byok_next.d")), false);

        assert.equal(existsSync(join(profile, sub, "nsh_core-aaaa1111.rlib")), true);
        assert.equal(existsSync(join(profile, sub, "libnsh_macos_app-bbbb2222.rmeta")), true);
        assert.equal(existsSync(join(profile, sub, "nsh_base-cccc3333.d")), true);
        assert.equal(existsSync(join(profile, sub, "aws_lc_sys-dddd4444.rlib")), true);
        assert.equal(existsSync(join(profile, sub, "quickjs_jit_sys-eeee5555.rlib")), true);
      }
    }
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});
