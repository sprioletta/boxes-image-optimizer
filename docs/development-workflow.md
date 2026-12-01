# Development Workflow

This document defines the project's branch, versioning, baseline, tag, release, and validation conventions.

## Source of truth

- GitHub is the authoritative source of truth.
- Development changes are made on the active milestone branch.
- Local checkouts are used to pull, build, test, and validate changes.
- Do not merge branches or change the default branch without an explicit project decision.

## Branch strategy

| Branch | Purpose | Policy |
|---|---|---|
| `prototype/0.1.0-baseline` | Foundational 0.1.0 baseline | Frozen; do not modify |
| `prototype/0.2.0-interface` | Current 0.2.0 milestone | Active development branch |
| `main` | Stable product line | Create when the project is approaching its first stable 1.0.0 release |

Create one clearly named development branch for each future milestone when that milestone begins. Keep the branch structure intentionally small. Do not create release, hotfix, or integration branches unless a concrete need arises.

The 0.1.0 baseline is preserved by its branch and Git history. It is a development reference point, not a public release, so no `v0.1.0` tag or GitHub release is required.

## Versioning

Use Semantic Versioning:

- **Major** (`1.0.0`): first stable product release; later major versions may introduce incompatible changes.
- **Minor** (`0.2.0`, `0.3.0`, ...): a planned development milestone or feature phase.
- **Patch** (`0.2.1`, `0.2.2`, ...): a corrective update to an already published milestone or release when a separately identifiable patch is warranted.

During an active milestone, ordinary fixes, refactoring, documentation changes, and iterative improvement batches do not increment the version. Do not bump the version for every development batch.

`Cargo.toml` is the authoritative package version. Keep the root package version in `Cargo.lock` synchronized. The UI and package metadata should derive the version from the package definition rather than duplicating hard-coded values.

## Milestone tags

Create an annotated Git tag only when a milestone has reached its agreed exit criteria.

For a milestone tag:

1. Complete the milestone scope and update its documentation.
2. Run the full local validation sequence successfully.
3. Confirm `Cargo.toml` and `Cargo.lock` agree.
4. Confirm the working tree is clean and the intended commit is on the milestone branch.
5. Create an annotated tag on that exact commit and push it to GitHub.

Example, only after 0.2.0 is complete and validated:

```bash
git switch prototype/0.2.0-interface
git status --short
git tag -a v0.2.0 -m "Boxes Image Optimizer 0.2.0"
git push origin v0.2.0
```

Tags are immutable references: never move, overwrite, or reuse a published tag. If a published release needs correction, publish a new patch version and a new tag.

## GitHub releases

A Git tag marks a validated source milestone. A GitHub Release is created only when there is a distributable deliverable and release notes are ready.

A milestone may therefore have a tag without an immediate public release. Do not create a release merely because a development version number exists.

## Validation gate

Before tagging a milestone, run:

```bash
cargo fmt -- --check
cargo build
cargo test
cargo clippy --all-targets --all-features -- -D warnings
```

Also verify:

- All commands complete successfully.
- Documentation reflects the delivered behavior and known limitations.
- The package version is consistent in `Cargo.toml` and `Cargo.lock`.
- `git status --short` is clean.
- No unapproved destructive or image-processing workflow has been introduced.

Local validation is the acceptance gate for the milestone. Do not claim a build or test passed until its output has been observed.

## Development cadence

- Work in coherent, reviewable batches of meaningful changes.
- Validate locally after each agreed batch before starting the next one.
- Keep changes within the active milestone scope.
- Record deferred capabilities and their rationale in the roadmap.
- Make architectural changes when justified by an actual requirement or discovered limitation; avoid speculative rewrites.
- Preserve explicit project decisions about features that are out of scope.

## Current project state

- Baseline: `prototype/0.1.0-baseline` (frozen, no release tag).
- Active milestone: `prototype/0.2.0-interface`.
- Current development version: `0.2.0` (not yet tagged or released).
- Next tag: `v0.2.0`, after the 0.2.0 exit criteria and validation gate are satisfied.
- `main`: intentionally deferred until the project is approaching its first stable release.
