# Product roadmap

This roadmap describes the 0.1.0 baseline and the 0.2.0 design-and-refinement milestone.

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

## 0.2.0 — Interface design, refinement and architectural consolidation

### Primary objective

Bring the user interface and experience to approximately 90% design maturity: polished, cohesive, consistent, ergonomic, and close to its intended final design. Use and improve the existing real capabilities exposed by the worker D-Bus contract and persistent stores instead of building a disconnected mock interface or duplicating working functionality.

### Priorities
1. Refine the application shell, navigation, layout, visual identity, typography, spacing, icons, and reusable UI components.
2. Polish Overview using actual worker snapshots, inventory, job activity, and events.
3. Refine Machines and machine-detail presentation using the existing inventory and discovery data.
4. Refine Jobs and job-detail presentation using persistent job records, transitions, and existing recovery assessments.
5. Improve the presentation and usability of recovery diagnostics and metadata-only artifact inspection.
6. Refine Logs and event presentation, filtering or navigation where supported, and copying/exporting where feasible.
7. Harmonize loading, empty, error, unavailable, interrupted, and other relevant states; improve window-size adaptation and GNOME/libadwaita conventions.
8. Exploit the existing D-Bus APIs and persistent infrastructure efficiently, improve responsiveness and avoid unnecessary duplication.
9. Identify, correct and validate architectural problems when required for reliability, maintainability, modularity, performance, or future evolution. Avoid unnecessary rewrites or theoretical refactoring.
10. Document and prioritize prospective functionality and technical needs for later milestones.

### Architectural consolidation

Architecture review is a transversal activity during this milestone, not a separate speculative audit. When an actual issue or necessary limitation is identified, make an appropriately scoped correction, add or adjust tests, and document consequential decisions. Consider UI/core separation, worker responsibilities and lifecycle, D-Bus contracts, persistence, job state consistency, error handling, and module boundaries as relevant to the work. Do not resume a separate security audit unless explicitly requested.

### Completion criteria

The milestone is considered complete when:
- The interface is approximately 90% mature in design and structure, with principal pages and interactions substantially stabilized.
- Existing worker/D-Bus capabilities are used effectively and represented honestly.
- Visual and interaction conventions are consistent across pages and states.
- Necessary architectural issues identified during the work have been corrected and validated, or clearly documented with rationale.
- Tests and local validation remain passing.
- Documentation accurately describes the actual behavior and limitations.
- A prioritized list and direction for future functionality is established.

### Out of scope

0.2.0 is not intended to deliver a real image-compression or destructive optimization workflow. Connecting image-modifying operations, automatic restoration, or the historical compression engine is not implied by interface work or architectural consolidation and requires a separately scoped design and validation.

## Development principles

1. Keep D-Bus contracts, worker lifecycle, and persistent state explicit.
2. Keep GNOME-specific discovery behind provider boundaries and preserve distribution-independent core boundaries.
3. Keep UI actions aligned with operations that the worker actually supports.
4. Distinguish implemented behavior from planned behavior in all documentation.
5. Make recovery decisions evidence-based and explicit; diagnostic consistency is not authorization.
6. Preserve original data until required verification has succeeded, when image-modifying workflows are eventually introduced.
7. Avoid unnecessary rewrites; architectural corrections should have a clear reason and tests.
8. Use coherent development batches and validate locally before continuing.
