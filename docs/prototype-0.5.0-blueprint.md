# 0.5.0 Prototype Blueprint

> **PROTOTYPE** — architectural and UX redesign. This document defines direction, not a promise that every component is implemented.

## Scope
- Linux desktop distributions; native GNOME Boxes image workflow only.
- Focus on GNOME Boxes-managed QCOW2 images. Confirm actual formats, paths and discovery behavior through platform audit; do not silently broaden scope.
- GTK4/libadwaita UI, separate persistent worker, durable jobs, recovery and structured logs.
- No migration to other hypervisors or generalized format manager in this prototype.

## Architecture principles
1. UI is a client; no image mutation or long-running process is owned by the UI lifecycle.
2. Worker validates requests independently and executes a single mutating job at a time initially.
3. Domain/core modules have no GTK dependency.
4. Platform-specific discovery, paths, dependency checks, service lifecycle and IPC are isolated behind interfaces.
5. Persist job state transitions and structured events before acknowledging critical operations.
6. Crash recovery is conservative: inspect transaction artifacts, preserve originals and require explicit recovery decisions when state is ambiguous.
7. Capability detection, not distro-name branching. No package-manager-specific execution.
8. All operations are traceable through job/image IDs and durable logs; redact secrets and avoid noisy repetitive messages.

## Proposed workspace boundaries
- `app-ui`: libadwaita presentation, navigation, client state.
- `domain`: image/job/event models and policies.
- `image-engine`: read-only inspection and guarded QCOW2 operations.
- `worker`: queue, execution, lifecycle, recovery.
- `ipc`: local authenticated-by-filesystem Unix socket protocol, versioned.
- `platform-linux`: Boxes discovery, user systemd integration, dependencies and paths.
- `storage`: SQLite persistence for jobs, state transitions, structured logs and settings (schema migrations required).

These boundaries may initially be modules in a single Cargo package or a workspace; decide after dependency and packaging review.

## Worker lifecycle
- systemd user service; GUI can connect, disconnect and reconnect.
- Worker state and heartbeat exposed through IPC.
- Graceful shutdown is not required to finish a job; UI closure must not interrupt work.
- Startup recovery runs before queue processing.
- Initial policy: one active mutation job, serialized queue, no automatic retry of unsafe/ambiguous interrupted jobs.
- Optional user linger is a system configuration choice, clearly explained rather than enabled silently.

## IPC
Versioned request/response/event protocol over Unix socket.
Initial commands: status, list jobs, submit job, cancel queued job (not running destructive stage), job details, logs query, refresh inventory.
Socket permissions and ownership must restrict access to the user's session.
Validate paths and job IDs; never trust UI-provided eligibility or metadata.
IPC reconnect must return authoritative state and missed events/history.

## Persistence
SQLite with transactions, schema versioning and retention policies.
Store job IDs, image identity/fingerprint, requested operation, stage, state, timestamps, worker identity/heartbeat, result, recovery markers and event/log rows.
Logs must remain available when the UI or worker restarts. Avoid secrets and excessively repetitive output.

## Safety and transaction recovery
Retain existing proven safeguards as reference, re-audit and reimplement with worker ownership:
- source regular-file and identity checks; no symlinks/hardlink hazards;
- image-in-use and exclusive locking checks;
- conservative QCOW2 eligibility; reject unsupported chains/snapshots/diagnostic findings;
- temporary output, validation, content compare, metadata preservation, backup and atomic install/rollback;
- transaction state persisted before and after each critical phase;
- interrupted job recovery never assumes conversion/replacement succeeded.
Recovery cases need documented state diagrams and fault-injection tests.

## UI goals
Professional GNOME-native application, adaptive layout, accessible keyboard/focus, light/dark themes, reusable widgets, polished empty/loading/error states.
Navigation: Overview, Images, Jobs, Logs, Settings.
- Overview: worker connectivity, concise inventory stats, active job, recent activity and actionable alerts.
- Images: searchable inventory, status and clear selected-image details/action.
- Jobs: queue, active stage, history and job-specific logs.
- Logs: searchable/filterable structured events, contextual detail and export.
- Settings: worker/service behavior, backup policy, retention, diagnostic verbosity.
No technical data is duplicated unnecessarily; detail and logs remain contextual.

## Cross-distribution strategy
- Detect capabilities, executable availability and versions.
- Use freedesktop/XDG paths and user service mechanisms where available.
- Keep optional platform dependencies optional and explain missing capabilities.
- Test package/runtime assumptions on Fedora, Ubuntu/Debian and Arch-family systems; expand based on CI feasibility.
- Packaging formats are delivery concerns and must not leak into engine logic.

## Quality gates
- Unit tests for domain and transaction state machine.
- IPC protocol and reconnect tests.
- Worker crash/restart and system restart simulations.
- Fault injection at every transaction boundary.
- UI visual review at multiple sizes and in light/dark mode.
- Integration testing with disposable QCOW2 images; never use user production images.
- fmt, build, tests, clippy with warnings denied.
