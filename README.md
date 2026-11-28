# Boxes Image Optimizer

A native GNOME application for discovering, inspecting, and safely optimizing virtual disk images used by GNOME Boxes and QEMU.

> **Status:** early development — Phase 0 foundation. No image modification or compression is implemented yet.

## Goals
- Discover image files without modifying them.
- Report image metadata and storage usage.
- Estimate optimization opportunities conservatively.
- Optimize only through explicit, validated, recoverable workflows.
- Provide a native GTK4/libadwaita interface, written in Rust.

## Safety principles
- Discovery and analysis are read-only.
- Images associated with running virtual machines must not be modified.
- The initial optimization design will create and validate a separate output before any replacement.
- No destructive action without explicit user confirmation.
- Unsupported, ambiguous, or failed operations are reported rather than guessed.

## Development

Dependencies on Fedora (names may vary by release):

```bash
sudo dnf install gtk4-devel libadwaita-devel qemu-img
```

Build and checks:

```bash
cargo build
cargo test
cargo fmt -- --check
cargo clippy --all-targets --all-features -- -D warnings
```

## Project
See [architecture](docs/architecture.md), [safety](docs/safety.md), and [roadmap](docs/roadmap.md).

## License
MIT. See [LICENSE](LICENSE).
