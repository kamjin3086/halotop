# Design + plan: version normalization (plain semver, 0.3.0)

Date: 2026-12-30. Status: approved in conversation (user: "版本号按推荐，更新的放弃").

## Problem

Two numbering schemes coexist: `Cargo.toml` carries the upstream base (`0.2.6`,
so `halotop -v` and the JSON `version` field print `0.2.6`) while releases are
tagged `v0.2.6-halotop.N`. The fork has long since diverged from upstream 0.2.6
(rename, 45 themes, `--print --json`, pickers, tmpfs line), so the shared base
is misleading and `-v` disagrees with the release users install.

## Decision

- Plain semver for the fork: `Cargo.toml` version becomes `0.3.0`; tags are
  `v<crate-version>` (`v0.3.0`, …). `-v` and the JSON `version` field already
  read `env!("CARGO_PKG_VERSION")`, so they follow automatically.
- Starting point `0.3.0`, not `1.0.0`: 1.0.0 is a stability promise the fork
  has not earned (no update story, young fork surface). 0.3.0 honestly marks
  the third semantic increment of the fork.
- Old `v0.2.6-halotop.1..5` tags stay as history; they stop evolving.
- `halotop update` is **out of scope** (decided against; self-replace has
  root/atomicity/checksum/symlink-layout maintenance burden, advisory-check
  was declined too).
- Guardrail: the release workflow fails when the dispatch `tag` input does not
  equal `v` + the `Cargo.toml` version, so `-v` and the release tag cannot
  drift again. A repo test pins README/SKILL/CHANGELOG to the crate version.

## Plan

1. RED: `tests/cli.rs` test `readme_changelog_and_skill_track_the_cargo_version`
   parses `Cargo.toml` version and asserts README, `skills/halotop/SKILL.md`
   and `CHANGELOG.md` reference it. Fails before the bump.
2. Bump `Cargo.toml` to `0.3.0` (Cargo.lock follows).
3. CHANGELOG: move the `[Unreleased]` content into `## [0.3.0] - 2026-12-30`,
   keep an empty `[Unreleased]` placeholder, fix the compare links at the foot.
4. README: install one-liner and dispatch example point at `v0.3.0`; the
   historical note about the `.1` asset stays (it is history).
5. `skills/halotop/SKILL.md`: install URL points at `v0.3.0`.
6. `release.yml`: tag-description example `v0.3.0`; new step fails the run
   when `inputs.tag != v<Cargo.toml version>`.
7. Gates (fmt / clippy -D warnings / test / python unittest), commit as one
   focused change, tag `v0.3.0`, push, dispatch the release workflow, verify
   the published asset prints `halotop 0.3.0` and its JSON `version` matches,
   then refresh the local `/usr/local/bin/halotop`.

## Risks / rollback

Single commit on top of `ed1391a`; revert is one `git revert`. Published tags
are immutable, so a wrong tag cannot be reused — the version bump is the only
point of no return and it is gated by the local test + CI step.
