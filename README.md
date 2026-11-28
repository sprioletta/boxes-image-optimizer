# Boxes Image Optimizer

A native GNOME application for discovering, inspecting, and safely optimizing virtual disk images used by GNOME Boxes and QEMU.

**Status:** Early development. Phase 0 foundation and Phase 1 UI shell underway. No disk scanning or image modifications are implemented.

## Features planned
- Intelligent, read-only image discovery
- Image metadata and storage summaries
- Conservative compression estimates
- Safe optimization to separate candidate files
- Validation, recovery, and history
- Native GTK4/libadwaita UI

## Safety
The current app does not scan or modify files. The project requires read-only discovery, conservative activity checks, and validated separate outputs before considering replacement.

## Fedora prerequisites
```bash
sudo dnf install gtk4-devel libadwaita-devel qemu-img
```

## Build and checks
```bash
cargo build
cargo test
cargo fmt -- --check
cargo clippy --all-targets --all-features -- -D warnings
```

## Documentation
- [Architecture](docs/architecture.md)
- [Safety model](docs/safety.md)
- [UI guidelines](docs/ui.md)
- [Roadmap](docs/roadmap.md)

License: MIT.
