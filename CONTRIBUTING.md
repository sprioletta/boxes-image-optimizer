# Contributing

## Quality bar
- Format with rustfmt.
- Keep Clippy warning-free.
- Add tests for logic and safety-related behavior.
- Avoid unsafe Rust. Any exception must be justified and documented.
- Do not implement destructive operations without documented safety review.

## Changes
Prefer small, focused commits. Document module contracts and user-visible behavior. Do not report operations as successful unless they have actually succeeded.


## Versioning
- Follow Semantic Versioning (MAJOR.MINOR.PATCH).
- Keep the package version in `Cargo.toml` authoritative; `Cargo.lock` and the UI version display must match it.
- Use development branch names and commit messages to describe work; do not increment the patch version for each development batch.
- Add AppStream release metadata and a Git tag only when publishing an actual release.
- See [Versioning](docs/versioning.md) for the project policy.
