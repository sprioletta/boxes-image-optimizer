# Architecture

Boxes Image Optimizer 0.6.0 is a native GTK 4/libadwaita desktop client backed by an independent per-user D-Bus worker. The desktop process presents persisted worker state; the worker owns GNOME Boxes discovery, SQLite state, and its background refresh and heartbeat loops.

This document describes the implementation in the 0.6.0 codebase. It distinguishes infrastructure that exists from image-optimization workflows that are not yet connected to the worker.

## Process boundaries

### Desktop application

- `src/main.rs` delegates to `src/ui::run`.
- `src/ui/app.rs` creates the Adwaita application.
- `src/ui/window.rs` builds the Overview, Machines, Jobs, and Logs destinations and communicates with the worker over the session bus.
- `src/ui/pages.rs` contains the GTK page composition and presentation logic.

The UI is a client of worker state. It is not the owner of discovery, persistent job history, or the worker heartbeat.

### Independent worker

- `src/bin/worker.rs` is the D-Bus process entry point.
- `src/core/worker_runtime.rs` starts the runtime, owns the worker lease and stores, maintains the cached snapshot, and runs background heartbeat and inventory-refresh threads.
- `src/core/libvirt_provider.rs` reads the per-user libvirt session at `qemu+unix:///session`.
- `src/core/boxes_discovery.rs` parses domain XML and evaluates GNOME Boxes provenance and disk declarations.
- `src/core/machine_inventory.rs` maps provider snapshots into the machine inventory exposed to the UI.

The worker is registered as:

| D-Bus property | Value |
|---|---|
| Bus name | `io.github.sprioletta.BoxesImageOptimizer.Worker` |
| Object path | `/io/github/sprioletta/BoxesImageOptimizer/Worker` |
| Interface | `io.github.sprioletta.BoxesImageOptimizer.Worker1` |
| Packaged executable | `/usr/libexec/boxes-image-optimizer-worker` |

The D-Bus activation file is `data/dbus-1/services/io.github.sprioletta.BoxesImageOptimizer.Worker.service`.

## Runtime lifecycle

1. The worker acquires a per-user singleton lease. A second instance must not take ownership of the same worker state.
2. It opens the event and job stores in the per-user state directory and registers an instance-scoped heartbeat.
3. Jobs that were active when the previous worker stopped are transitioned to `Interrupted`. Queued jobs are not silently started.
4. The worker records its startup event and starts a heartbeat loop (five-second interval).
5. A background inventory loop reads the GNOME Boxes libvirt session and refreshes the cached machine snapshot (30-second interval, or on request).
6. The D-Bus interface serves bounded snapshots, events, jobs, transitions, recovery assessments, and artifact-inspection reports.
7. On shutdown, background threads are joined, the heartbeat registration is cleared for that instance, and the singleton lease is released.

The inventory snapshot is cached in memory between refreshes. Persistent job and event records remain in SQLite across GUI and worker restarts.

## Persistence

Both stores use the per-user state database:

- `$XDG_STATE_HOME/boxes-image-optimizer/events.sqlite3`, when `XDG_STATE_HOME` is set.
- Otherwise, `~/.local/state/boxes-image-optimizer/events.sqlite3`.

`src/core/event_store.rs` stores timestamped events with severity, component, code, optional job/machine/disk identifiers, stage, duration, and structured context. The worker API limits event responses to the most recent 200 entries.

`src/core/job_store.rs` stores job records, state transitions, worker heartbeat ownership, artifact manifests, and artifact-inspection reports. Transition history and artifact-inspection reports are protected against updates and deletion by SQLite triggers.

SQLite access is serialized inside each store. Database files are opened through `src/core/secure_sqlite.rs`, which applies the application's private state-directory and file-handling safeguards.

## Jobs and recovery boundary

The job model defines lifecycle states such as `Queued`, `Validating`, `Preparing`, `BackingUp`, `Compressing`, `Verifying`, `Installing`, `Completed`, `Failed`, `Cancelled`, and recovery-related states.

The presence of these states and their persistent storage does not mean that a complete optimization executor is currently connected. The 0.6.0 worker API does not expose a method to create, start, cancel, or resume an optimization job. The UI currently presents stored job state and history.

Recovery is deliberately conservative:

- An active job found after restart is marked `Interrupted`.
- A queued job remains queued.
- Recovery assessment can require manual intervention or artifact inspection.
- Even consistent evidence is reported as awaiting a coordinator; it is not permission to resume or modify an image.
- Artifact inspection reads metadata for registered artifacts and persists an immutable report. It does not alter those artifacts.

The D-Bus recovery and inspection methods are diagnostic operations, not recovery execution commands.

## Discovery model

The current provider reads the GNOME Boxes per-user libvirt session. It does not scan arbitrary folders or all system-wide libvirt connections.

A disk is represented as a declared QCOW2 candidate only when the parsed domain metadata establishes the expected GNOME Boxes provenance and the disk declaration meets the supported file-backed, disk-device, QCOW2, writable, and inactive-machine conditions. A candidate is an inventory classification, not authorization to optimize the file.

Discovery and inventory modules are designed to report uncertainty rather than infer missing metadata.

## Existing but disconnected modules

The crate still contains earlier image-analysis and optimization modules, including `src/core/discovery.rs`, `src/core/compression.rs`, and `src/core/optimizer.rs`. Their presence in the source tree must not be interpreted as proof that the 0.6.0 worker or its current UI invokes them. The current worker D-Bus surface is inventory, persistence, job-state inspection, heartbeat, and recovery diagnostics.

Connecting an image-modification workflow to the worker requires a separate, explicit implementation and validation effort.

## Design principles

- Keep GTK presentation separate from worker lifecycle and persistent state.
- Treat libvirt discovery as read-only.
- Preserve provenance and uncertainty in the inventory.
- Persist state transitions and operational events.
- Never resume interrupted work implicitly.
- Keep artifact inspection separate from artifact modification.
- Do not describe a declared candidate, a recovery assessment, or an inspection report as authorization to optimize or recover an image.
