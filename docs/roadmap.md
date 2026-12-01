# Product roadmap

This roadmap describes the current 0.1.0 baseline and the restart of the next development milestone. It separates implemented infrastructure from workflows that are not yet connected end to end.

## 0.1.0 — Current baseline

### Desktop application

- Native GTK 4/libadwaita application.
- Four destinations: Overview, Machines, Jobs, and Logs.
- Worker status and heartbeat presentation.
- Machine inventory, GNOME Boxes provenance, declared disk candidates, and discovery issues.
- Persistent job summaries and transition history.
- Recent worker event history with copyable loaded entries.
- Read-only recovery-plan and artifact-inspection diagnostics.
- Application version and local build number displayed in the interface.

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

## Explicit limitations in 0.1.0

The following are not complete user-facing workflows:

- Creating or submitting optimization jobs from the UI.
- Executing the queued job lifecycle through the worker.
- Connecting the previous compression and optimizer implementation to the worker.
- Starting, cancelling, resuming, or automatically recovering image operations through D-Bus.
- A user-configurable discovery scope or arbitrary libvirt connection manager.
- A complete end-to-end optimization workflow managed independently of the GUI.

The source tree still contains earlier discovery, compression, and optimizer modules. Their presence does not mean they are invoked by the current worker workflow.

## 0.2.0 — Development milestone restarted

The 0.2.0 milestone is being restarted from the 0.1.0 baseline. Earlier 0.2.0 plans, partial changes, and assumptions are not treated as requirements or completed work.

Before implementation, this milestone will establish:
- A clearly bounded user-facing objective.
- Explicit functional requirements and acceptance criteria.
- A prioritized implementation sequence.
- UI behavior aligned with capabilities that are actually implemented.
- Documentation and tests updated with each accepted behavior.

No image optimization execution is authorized or implied by this milestone reset. Connecting the historical compression engine to the worker requires a separately defined and validated design.

## Development principles

1. Keep the D-Bus contract, worker lifecycle, and persistent state model explicit and versioned.
2. Keep GNOME-specific discovery behind provider boundaries and preserve distribution-independent core boundaries.
3. Define job submission and execution contracts before exposing operation controls.
4. Specify safety preconditions, artifact lifecycle, cancellation semantics, and crash behavior before integrating image modification.
5. Make recovery decisions evidence-based and explicit; diagnostic consistency is not authorization.
6. Expand tests for worker restart, concurrent instances, persistence failures, and recovery boundaries.
7. Keep UI actions aligned with operations that the worker actually supports.
8. Distinguish implemented behavior from planned behavior in all documentation.
9. Preserve original data until every required verification step has succeeded.
10. Never resume interrupted work solely because it was previously active.
