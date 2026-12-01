# Versioning policy

Boxes Image Optimizer uses Semantic Versioning: `MAJOR.MINOR.PATCH`.

The new project version sequence starts at **0.1.0**. Earlier experimental version numbers are not part of the active product version history.

## Version increments

- **PATCH** (`0.1.1`): backward-compatible fixes and refinements.
- **MINOR** (`0.2.0`): backward-compatible user-facing capabilities or significant milestones.
- **MAJOR** (`1.0.0`): first stable product contract, when the application is ready for general use.

While the major version is zero, the product is under active development and compatibility is not guaranteed.

## Single source of truth

- `Cargo.toml` is the authoritative application version.
- `Cargo.lock` must contain the matching package version.
- The interface displays `CARGO_PKG_VERSION` and the build number generated at compile time; never hardcode the application version in UI code.\n- `build.rs` increments the local `.build-number` counter whenever Cargo reruns the package build script for a rebuild. The counter is ignored by Git and is shared by debug and release builds. A no-op `cargo build` that performs no compilation does not increment it; `cargo clean` does not reset it.
- AppStream release entries and Git tags are created only for actual published releases.
- `CHANGELOG.md` records published milestones, not every development batch.

## Branches and development batches

Branch names describe the target milestone or work area. Development batches and commits do not independently increment the application version. Stable and prototype branches must remain clearly distinguished.
