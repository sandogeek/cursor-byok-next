---
name: nsh-upgrade
description: 'Synchronize the bundled NSH skills (`nsh` and `nsh-design-guides`) in this repo from upstream `longbridge/nsh` at the tag matching the pinned nsh crate version, in one pass. Use when the user asks to update, upgrade, sync or refresh the nsh skills, or after bumping nsh-core/nsh-base.'
---

# NSH Skills Upgrade

Sync **both** bundled NSH skills at once from upstream
[`longbridge/nsh`](https://github.com/longbridge/nsh):

- `.agents/skills/nsh/` (SKILL.md + `references/*.md`)
- `.agents/skills/nsh-design-guides/` (SKILL.md + `references/design-guides.md`)

The `rust-*` skills (rust-best-practices, rust-port, rust-review) are **not** part
of NSH; leave them alone.

## Rule: match the pinned version, not `main`

The two skills must describe the nsh API this repo actually compiles against.
`apps/desktop/Cargo.toml` pins `nsh-core` / `nsh-base` to an exact version
(`=X.Y.Z`). Track the upstream **tag `vX.Y.Z`**, not `main`.

`main` may document APIs that do not exist in the pinned release — e.g. `main`
references `nsh_core::cache_dir()`, which is absent from `0.8.1`. Syncing `main`
would teach the agent APIs the build cannot use.

## Steps

Copy this checklist and track progress:

```
- [ ] Confirm target tag (Cargo pin == installed nsh --version)
- [ ] Verify the two skill dirs have no local edits
- [ ] Download upstream tag tarball
- [ ] Replace the two skill dirs and verify diff is empty
- [ ] Report and (optionally) commit
```

**1. Confirm the target tag.** From the repo root:

```sh
cd "$(git rev-parse --show-toplevel)"
VERSION=$(grep -m1 '^nsh-core' apps/desktop/Cargo.toml | sed -E 's/.*"=([0-9.]+)".*/\1/')
TAG="v$VERSION"
echo "target: $TAG"
nsh --version            # its commit must equal tag $TAG's commit
grep -m1 '^nsh-base' apps/desktop/Cargo.toml
```

If `nsh --version` and the Cargo pin disagree, stop and reconcile (bump the pin or
the CLI) before syncing — do not sync skills to a version the code doesn't use.

**2. Guard against local edits.** These are vendored references (see `AGENTS.md`),
so there should be no local changes:

```sh
git status --porcelain -- .agents/skills/nsh .agents/skills/nsh-design-guides
```

If anything shows up, ask the user before overwriting. Never hand-merge.

**3. Download the tag and replace both dirs.** `git clone` can fail in the sandbox
on `.git/hooks`; use the source tarball instead. The tarball extracts to
`nsh-<version>` (e.g. `nsh-0.8.1`, no leading `v`):

```sh
rm -rf .nsh-upstream-tmp && mkdir -p .nsh-upstream-tmp
curl -sSL "https://github.com/longbridge/nsh/archive/refs/tags/$TAG.tar.gz" \
  -o .nsh-upstream-tmp/src.tar.gz
tar -xzf .nsh-upstream-tmp/src.tar.gz -C .nsh-upstream-tmp
SRC=".nsh-upstream-tmp/nsh-${TAG#v}/skills"
for s in nsh nsh-design-guides; do
  rsync -a --delete "$SRC/$s/" ".agents/skills/$s/"
done
```

`rsync --delete` makes each target byte-identical to upstream, including removing
files upstream dropped.

**4. Verify, then clean up.**

```sh
diff -rq .agents/skills/nsh "$SRC/nsh"
diff -rq .agents/skills/nsh-design-guides "$SRC/nsh-design-guides"   # both print nothing
rm -rf .nsh-upstream-tmp
git status --porcelain -- .agents/skills                            # only M on the synced files
```

**5. Report and commit.** Summarize the tag and `git diff --stat -- .agents/skills`.
Commit only the two skill dirs, Conventional Commits in this repo:

```
chore(nsh): update bundled NSH skills to vX.Y.Z
```

Body: note the synced tag, that it matches the pinned `nsh-core`/`nsh-base`, and
why `main` is not used. Leave unrelated dirty files unstaged. Do not push unless
asked.

## Notes

- Update both dirs together; `nsh` links into `nsh-design-guides` and vice versa,
  so a half-sync leaves dangling section names.
- If the tarball path differs (e.g. tag layout changes), list
  `.nsh-upstream-tmp/*/skills` before rsync to confirm `$SRC`.
- After a crate bump (`nsh-core`/`nsh-base` to a new `=X.Y.Z`), rerun this skill in
  the same change so skills and build stay aligned.
