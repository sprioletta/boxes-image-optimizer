# Product roadmap

This roadmap describes the 0.1.0 application as it exists in the repository. It separates implemented infrastructure from workflows that are represented by data models but are not yet connected end to end.

## 0.1.0 starting baseline

### Desktop application

- Native GTK 4/libadwaita application.
- Four destinations: Overview, Machines, Jobs, and Logs.
- Worker status and heartbeat presentation.
- Machine inventory, GNOME Boxes provenance, declared disk candidates, and discovery issues.
- Persistent job summaries and transition history.
- Recent worker event history with copyable loaded entries.
- Read-only recovery-plan and artifact-inspection diagnostics.

### Worker and persistence

- Independent per-user D-Bus worker process.
- Read-only discovery through the GNOME Boxes per-user libvirt session.
- Current and legacy GNOME Boxes metadata namespace handling.
- SQLite-backed event history and job records.
- Persistent job transitions, artifact manifests, inspection reports, and worker heartbeat.
- Singleton worker lease and instance-scoped heartbeat registration.
- Interrupted-job detection at worker startup.
- Conservative recovery assessment that does not resume jobs implicitly.
- Metadata-only artifact inspection with immutable stored reports.

## Explicit current limitations

The following are not complete user-facing workflows in 0.1.0:

- Creating or submitting optimization jobs from the UI.
- Executing the queued job lifecycle through the worker.
- Connecting the previous compression and optimizer implementation to the worker.
- Starting, cancelling, resuming, or automatically recovering image operations through D-Bus.
- A user-configurable discovery scope or arbitrary libvirt connection manager.
- A complete end-to-end optimization workflow managed independently of the GUI.

The source tree still contains earlier discovery, compression, and optimizer modules. Their presence does not mean they are invoked by the current worker workflow.

## Current development milestone

The architecture baseline is established in 0.1.0. The active development focus is interface refinement and completion, with 0.2.0 as the next planned milestone. This target does not imply that the interface or optimization workflow is already complete.

## Development priorities

Future work should proceed in coherent, independently validated stages:

1. Keep the D-Bus contract, worker lifecycle, and persistent state model explicit and versioned.
2. Complete machine and disk inventory behavior, including useful provenance and discovery diagnostics.
3. Define a job-submission contract and validate its inputs before adding execution.
4. Design an explicit worker-owned execution coordinator and state-transition policy.
5. Integrate image operations only after their safety preconditions, artifact lifecycle, cancellation semantics, and crash behavior are specified.
6. Make recovery decisions evidence-based and explicit; do not turn diagnostic consistency into automatic authorization.
7. Expand tests for worker restart, concurrent instances, persistence failures, and recovery boundaries.
8. Keep UI actions aligned with operations that the worker actually supports.
9. Maintain distribution-independent core boundaries while keeping GNOME-specific discovery behind providers.
10. Update architecture, API, safety, and user documentation with every material behavior change.

## Release-quality principles

- Distinguish implemented behavior from planned behavior.
- Never present a declared candidate as an optimization authorization.
- Never describe an estimate as a guaranteed result.
- Keep read-only inspection separate from image modification.
- Persist meaningful state transitions and operational events.
- Preserve original data until every required verification step has succeeded.
- Never resume interrupted work solely because it was previously active.
- Explain unavailable operations and the conditions required before enabling them.
