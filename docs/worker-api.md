# Worker D-Bus API

This document describes the D-Bus interface implemented by `src/bin/worker.rs` in 0.5.0.

## Service identity

| Property | Value |
|---|---|
| Bus type | Session bus |
| Bus name | `io.github.sprioletta.BoxesImageOptimizer.Worker` |
| Object path | `/io/github/sprioletta/BoxesImageOptimizer/Worker` |
| Interface | `io.github.sprioletta.BoxesImageOptimizer.Worker1` |
| API version in snapshot | `1` |

The packaged D-Bus activation file starts `/usr/libexec/boxes-image-optimizer-worker`.

Methods return JSON-encoded strings for structured data. The D-Bus method signatures and JSON payloads are implemented in the worker and runtime; consumers should treat the API version as an explicit compatibility field rather than assuming that every optional field is present.

## Methods

| Method | Inputs | Result | Purpose |
|---|---|---|---|
| `GetSnapshot` | None | JSON string | Return the cached worker status and latest machine inventory snapshot. |
| `ListEvents` | `limit: u16` | JSON array string | Return recent persisted worker events. The runtime caps the result at 200. |
| `ListJobs` | `limit: u16` | JSON array string | Return persisted job records, with a runtime maximum of 200. |
| `GetJob` | `id: string` | JSON string | Return one persisted job by identifier. |
| `ListJobTransitions` | `id: string` | JSON array string | Return the persisted transition history for one job. |
| `GetRecoveryPlan` | None | JSON string | Return a read-only recovery assessment for interrupted or otherwise relevant jobs. |
| `InspectJobArtifacts` | `id: string` | JSON string | Inspect metadata for artifacts registered in the job manifest and persist the resulting report. |
| `ListArtifactInspectionReports` | `id: string, limit: u16` | JSON array string | Return stored artifact-inspection reports for one job. |
| `GetWorkerHeartbeat` | None | JSON string | Return the durable worker instance and latest heartbeat. |
| `Refresh` | None | No result | Queue a background inventory refresh and return without waiting for it to finish. |

A successful `Refresh` call means the request was accepted by the runtime. It does not mean that discovery has completed. Read `GetSnapshot` to observe the subsequent result and timestamp.

## Snapshot and worker status

The snapshot contains:

- `api_version`: worker snapshot API version.
- `status`: worker inventory/runtime status.
- `heartbeat_status`: heartbeat health state.
- `last_refresh_unix_seconds`: timestamp of the last completed refresh, when available.
- `inventory`: latest machine inventory, when available.
- `last_error`: most recent reported runtime or discovery error, when available.

The initial snapshot may report a starting state before the first inventory refresh completes.

## Persistence and bounds

The event and job methods read the worker's per-user SQLite state. The event history is persistent; `ListEvents` is a bounded view, not a request for the complete database history.

The runtime caps event and job list requests at 200 entries. The UI may request smaller lists. Job transition history and artifact-inspection reports are stored separately from the bounded event list.

## Recovery semantics

`GetRecoveryPlan` is read-only. It reports evidence and dispositions such as manual intervention required, artifact inspection required, or evidence consistent but awaiting a coordinator.

`InspectJobArtifacts` reads metadata for the exact artifact paths already registered in the job manifest. It then persists an inspection report. The inspection does not modify the artifacts and does not authorize restoration.

## Explicitly unsupported operations

The 0.5.0 interface does not define methods to:

- Create or submit a job.
- Start, pause, cancel, or resume a job.
- Execute compression or image optimization.
- Install a converted image or replace a source image.
- Restore, rename, or delete job artifacts.
- Automatically resolve a recovery disposition.

Job lifecycle states and persistent records are available for inspection, but the end-to-end job execution coordinator is not connected to this D-Bus API.
