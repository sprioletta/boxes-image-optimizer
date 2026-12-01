# Safety model

Boxes Image Optimizer 0.6.0 separates the current read-only worker workflow from image-modification code retained from earlier development. This distinction is important: the existence of a safety primitive or optimizer module in the source tree does not mean that the current worker exposes or executes an optimization operation.

## Current worker operations

The worker's current D-Bus surface supports:

- Reading the cached machine inventory.
- Requesting a background inventory refresh.
- Reading bounded event and job history.
- Reading job transition history.
- Reading the worker heartbeat.
- Reading a recovery assessment.
- Inspecting metadata for artifacts already registered in a job manifest and storing an inspection report.

The current D-Bus interface does not expose job submission, optimization start, cancellation, resume, rollback, or artifact mutation methods. The UI does not currently offer an end-to-end image optimization action.

## Discovery safety

The worker connects to the per-user GNOME Boxes libvirt session using the read-only provider. Domain XML is parsed into an inventory model; discovery does not authorize writes to disk images.

A disk is marked as a declared candidate only when the supported GNOME Boxes provenance and disk-declaration conditions are met. Candidate status is descriptive inventory data. It is not proof that a file is safe to modify and is not an authorization token.

Unknown or incomplete provenance is retained as unverified rather than promoted to trusted GNOME Boxes ownership.

## Persistent-state safety

The worker uses a per-user SQLite database under `$XDG_STATE_HOME/boxes-image-optimizer` or `~/.local/state/boxes-image-optimizer`.

The stores persist events, jobs, transitions, worker ownership, artifact manifests, and artifact-inspection reports. Job-transition history and artifact-inspection reports are protected against ordinary update and deletion through database triggers.

The database-opening layer applies private directory and file handling and rejects unsafe filesystem objects according to its implementation. These controls protect the application's own state files; they do not establish that a VM disk image is safe to optimize.

## Worker ownership and restart behavior

A singleton worker lease prevents a second worker instance from taking ownership of the same per-user runtime. The heartbeat is associated with a specific worker instance so that an older process cannot clear a newer instance's registration.

When the worker starts, jobs left in active states by a previous process are transitioned to `Interrupted`. Queued jobs are not started automatically. A restart is not treated as permission to continue an operation.

## Recovery and artifact inspection

Recovery assessment is fail-closed. Depending on available evidence, a job may require manual intervention, artifact inspection, or remain in an evidence-consistent state awaiting a coordinator.

Artifact inspection is metadata-only. It examines the exact artifacts registered in the job manifest and stores a versioned report. Reports are immutable history, not proof that an artifact is safe, complete, or suitable for restoration. Inspection does not restore, delete, rename, or otherwise modify artifacts.

No recovery disposition currently triggers an automatic resume or image modification.

## Legacy image-operation code

The repository retains earlier modules for image discovery, compression estimation, and guarded optimization. Those modules include additional checks around source identity, open handles, file locking, temporary output, verification, backup, and rollback.

They are not connected to the current 0.6.0 worker D-Bus workflow. Their presence must not be used to infer that the current UI or worker can perform those operations, or that their protections have been revalidated as part of the worker architecture.

## Operational limitations

- The inventory is a read-only view of the per-user libvirt session, not a complete view of every VM or process on the host.
- A declared candidate does not prove that no external process or remote host can access the underlying file.
- A recovery assessment is diagnostic and does not guarantee that restoration is possible.
- An artifact-inspection report describes observations made at inspection time; it is not a durable guarantee about later artifact contents.
- Persistent records can describe a job lifecycle even though the current worker does not execute that lifecycle end to end.

For important virtual machines, maintain independent backups and do not treat inventory or recovery diagnostics as a substitute for a tested recovery procedure.
