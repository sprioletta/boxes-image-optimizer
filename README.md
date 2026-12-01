# Boxes Image Optimizer

Boxes Image Optimizer is a native GNOME desktop application backed by an independent per-user worker. **Version 0.2.0 is the current development version**, building on the 0.1.0 baseline, representing the current implemented architecture and interface.

The desktop client is built with GTK 4 and libadwaita. The worker exposes its state through the session D-Bus and stores operational history in SQLite.

> **Current scope:** machine inventory, persistent state inspection, and read-only recovery diagnostics. The application does not yet expose an end-to-end image compression or optimization workflow through the worker or UI. Earlier image-analysis and optimizer modules remain in the source tree but are not connected to this workflow.

## 0.2.0 development focus

The 0.2.0 milestone focuses first on interface design and refinement, targeting approximately 90% design maturity. Work will polish and optimize the interface and the real functionality already exposed through D-Bus, including inventory, worker state, jobs, events, and diagnostics. Architectural problems will be corrected and validated when required, and future functionality will be identified and prioritized. This is a development objective, not a released feature set.

## Current capabilities

### Independent worker
- Runs separately from the desktop interface.
- Uses the per-user D-Bus session.
- Maintains a singleton lease and instance-scoped heartbeat.
- Refreshes the GNOME Boxes inventory in the background.
- Continues to own persistent state independently of the UI process.

### GNOME Boxes inventory
- Reads the per-user libvirt session at `qemu+unix:///session`.
- Recognizes current and legacy GNOME Boxes metadata namespaces.
- Reports machine state, provenance, disk attachments, and discovery issues.
- Classifies eligible inactive, writable, file-backed QCOW2 declarations as declared candidates.
- Keeps unverified provenance and incomplete discovery visible rather than guessing.

A declared candidate is an inventory classification, not authorization to modify an image.

### Persistent jobs and events
- Stores job records and state transitions in SQLite.
- Persists worker events, heartbeat ownership, artifact manifests, and artifact-inspection reports.
- Preserves transition and inspection-report history against ordinary updates and deletion.
- Marks active jobs as interrupted after a worker restart instead of silently resuming them.
- Exposes read-only recovery assessments and metadata-only artifact inspection.

### Desktop interface
- **Overview:** worker health, heartbeat, inventory summary, and job activity.
- **Machines:** GNOME Boxes machine and disk inventory.
- **Jobs:** persistent job records, transitions, and recovery diagnostics.
- **Logs:** recent worker events with a copy action.

## Architecture

The worker D-Bus service uses:

| Property | Value |
|---|---|
| Bus name | `io.github.sprioletta.BoxesImageOptimizer.Worker` |
| Object path | `/io/github/sprioletta/BoxesImageOptimizer/Worker` |
| Interface | `io.github.sprioletta.BoxesImageOptimizer.Worker1` |

The packaged service executable is installed at `/usr/libexec/boxes-image-optimizer-worker`. Its D-Bus activation file is installed under `/usr/share/dbus-1/services/`.

Persistent state is stored at `$XDG_STATE_HOME/boxes-image-optimizer/events.sqlite3`, or at `~/.local/state/boxes-image-optimizer/events.sqlite3` when `XDG_STATE_HOME` is not set.

See [Architecture](docs/architecture.md) and [Worker D-Bus API](docs/worker-api.md) for details.

## Build requirements

The project uses Rust 2024 edition and declares its minimum supported Rust version in `Cargo.toml`. On Fedora, install the native development dependencies:

```bash
sudo dnf install gcc pkg-config gtk4-devel libadwaita-devel libvirt-devel
```

Build the application and worker binaries:

```bash
cargo build --release --bins
```

Run the desktop application:

```bash
cargo run --release
```

For a development session, the worker can be launched separately:

```bash
cargo run --release --bin boxes-image-optimizer-worker
```

The packaged installation registers the worker with D-Bus activation. A source build alone does not install the system service file.

## Local validation

```bash
cargo fmt -- --check
cargo build
cargo test
cargo clippy --all-targets --all-features -- -D warnings
```

## Documentation

- [Architecture](docs/architecture.md)
- [Worker D-Bus API](docs/worker-api.md)
- [GNOME Boxes discovery](docs/discovery.md)
- [Safety model](docs/safety.md)
- [User interface](docs/ui.md)
- [Product roadmap](docs/roadmap.md)
- [Versioning policy](docs/versioning.md)
- [Changelog](CHANGELOG.md)

## License

MIT.
