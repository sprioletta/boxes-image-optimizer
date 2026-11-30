//! Long-lived, UI-independent worker runtime.
//!
//! The worker owns discovery refreshes and durable event history. D-Bus
//! methods only read cached state or enqueue work; they never perform libvirt
//! I/O or block on inventory refreshes.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock, mpsc};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::Serialize;
use serde_json::json;

use super::artifact_inspection::{ArtifactInspectionReport, inspect_manifest};
use super::event_store::{EventStore, NewAuditEvent};
use super::job_store::{JobStore, JobTransition, WorkerHeartbeat};
use super::libvirt_provider::ReadOnlyLibvirtProvider;
use super::machine_inventory::{MachineInventory, MachineInventoryService};
use super::recovery_coordinator::{ArtifactInspectionState, RecoveryCoordinator};
use super::worker_lease::WorkerLease;

static INSPECTION_REPORT_SEQUENCE: AtomicU64 = AtomicU64::new(1);

pub const WORKER_API_VERSION: u32 = 1;
pub const INVENTORY_REFRESH_INTERVAL: Duration = Duration::from_secs(30);
const EVENT_HISTORY_LIMIT: usize = 200;
const WORKER_HEARTBEAT_INTERVAL: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, Serialize)]
pub struct WorkerSnapshot {
    pub api_version: u32,
    pub status: &'static str,
    pub heartbeat_status: &'static str,
    pub last_refresh_unix_seconds: Option<u64>,
    pub inventory: Option<MachineInventory>,
    pub last_error: Option<String>,
}

impl Default for WorkerSnapshot {
    fn default() -> Self {
        Self {
            api_version: WORKER_API_VERSION,
            status: "starting",
            heartbeat_status: "starting",
            last_refresh_unix_seconds: None,
            inventory: None,
            last_error: None,
        }
    }
}

/// Clears this instance's durable heartbeat if startup or runtime ownership ends.
/// The instance-scoped delete cannot erase a newer worker's registration.
struct WorkerHeartbeatRegistration {
    job_store: Arc<JobStore>,
    instance_id: String,
}

impl Drop for WorkerHeartbeatRegistration {
    fn drop(&mut self) {
        if let Err(error) = self.job_store.clear_worker_heartbeat(&self.instance_id) {
            eprintln!("Boxes Image Optimizer could not clear registered worker heartbeat: {error}");
        }
    }
}

/// Shared read-only view of the worker's latest discovery state.
pub struct WorkerRuntime {
    snapshot: Arc<RwLock<WorkerSnapshot>>,
    refresh_sender: Option<mpsc::SyncSender<()>>,
    event_store: Arc<EventStore>,
    job_store: Arc<JobStore>,
    // Fields are dropped in declaration order: clear this instance's
    // heartbeat while the singleton lease is still held.
    _heartbeat_registration: WorkerHeartbeatRegistration,
    _worker_lease: WorkerLease,
    heartbeat_sender: mpsc::Sender<()>,
    heartbeat_thread: std::sync::Mutex<Option<thread::JoinHandle<()>>>,
    inventory_thread: std::sync::Mutex<Option<thread::JoinHandle<()>>>,
}

impl Drop for WorkerRuntime {
    fn drop(&mut self) {
        // Disconnect the refresh channel before joining so the inventory loop
        // can exit immediately instead of remaining detached after shutdown.
        self.refresh_sender.take();
        if let Ok(mut handle) = self.inventory_thread.lock() {
            if let Some(handle) = handle.take() {
                let _ = handle.join();
            }
        }

        let _ = self.heartbeat_sender.send(());
        if let Ok(mut handle) = self.heartbeat_thread.lock() {
            if let Some(handle) = handle.take() {
                let _ = handle.join();
            }
        }
        // The singleton lock is released only after background threads stop.
    }
}

impl WorkerRuntime {
    /// Start the background discovery loop using the native GNOME Boxes
    /// per-user libvirt session and a durable per-user event database.
    pub fn start() -> Result<Arc<Self>, String> {
        // Acquire the OS singleton lock before touching persistent job state.
        // A second worker must fail rather than interrupting the first worker's jobs.
        let worker_lease = WorkerLease::acquire()?;
        let event_store = Arc::new(EventStore::open_default()?);
        let job_store = Arc::new(JobStore::open_default()?);
        job_store.register_worker_heartbeat(worker_lease.instance_id(), worker_lease.pid())?;
        let heartbeat_registration = WorkerHeartbeatRegistration {
            job_store: Arc::clone(&job_store),
            instance_id: worker_lease.instance_id().to_owned(),
        };

        // Never resume work merely because it was active before a worker exit.
        // Persist an Interrupted transition and require a separate recovery
        // coordinator to reconcile the machine, disk and source-file identity.
        job_store.interrupt_active_jobs_after_restart()?;
        persist_restart_interruption_events(&job_store, &event_store)?;

        event_store
            .append(NewAuditEvent::new(
                "INFO",
                "worker",
                "worker.started",
                "Worker started and persistent event storage is available",
            ))
            .map_err(|error| format!("cannot persist worker startup event: {error}"))?;

        let (heartbeat_sender, heartbeat_receiver) = mpsc::channel();
        let snapshot = Arc::new(RwLock::new(WorkerSnapshot::default()));
        let heartbeat_snapshot = Arc::clone(&snapshot);
        let heartbeat_store = Arc::clone(&job_store);
        let heartbeat_events = Arc::clone(&event_store);
        let heartbeat_instance = worker_lease.instance_id().to_owned();
        let heartbeat_thread = thread::Builder::new()
            .name("boxes-worker-heartbeat".to_owned())
            .spawn(move || loop {
                match heartbeat_receiver.recv_timeout(WORKER_HEARTBEAT_INTERVAL) {
                    Ok(()) | Err(mpsc::RecvTimeoutError::Disconnected) => {
                        if let Err(error) = heartbeat_store.clear_worker_heartbeat(&heartbeat_instance) {
                            eprintln!("Boxes Image Optimizer could not clear worker heartbeat: {error}");
                        }
                        break;
                    }
                    Err(mpsc::RecvTimeoutError::Timeout) => {
                        match heartbeat_store.update_worker_heartbeat(&heartbeat_instance) {
                            Ok(true) => update_heartbeat_status(&heartbeat_snapshot, "healthy"),
                            Ok(false) => {
                                update_heartbeat_status(&heartbeat_snapshot, "ownership_lost");
                                append_event(&heartbeat_events, NewAuditEvent::new(
                                    "ERROR", "worker", "worker.heartbeat.ownership_lost",
                                    "Worker heartbeat record no longer belongs to this instance",
                                ));
                            }
                            Err(error) => {
                                update_heartbeat_status(&heartbeat_snapshot, "error");
                                let mut event = NewAuditEvent::new(
                                    "ERROR", "worker", "worker.heartbeat.failed",
                                    "Worker heartbeat could not be persisted",
                                );
                                event.context = json!({ "error": truncate(&error, 1024) });
                                append_event(&heartbeat_events, event);
                            }
                        }
                    }
                }
            })
            .map_err(|error| format!("cannot start worker heartbeat thread: {error}"))?;

        let (refresh_sender, refresh_receiver) = mpsc::sync_channel(1);
        let worker_snapshot = Arc::clone(&snapshot);
        let worker_event_store = Arc::clone(&event_store);

        let inventory_thread = thread::Builder::new()
            .name("boxes-inventory-refresh".to_owned())
            .spawn(move || {
                let service =
                    MachineInventoryService::new(ReadOnlyLibvirtProvider::gnome_boxes_session());
                run_refresh_loop(
                    || refresh_inventory(&service, &worker_snapshot, &worker_event_store),
                    refresh_receiver,
                    INVENTORY_REFRESH_INTERVAL,
                );
            })
            .map_err(|error| format!("cannot start worker inventory thread: {error}"))?;

        Ok(Arc::new(Self {
            snapshot,
            refresh_sender: Some(refresh_sender),
            event_store,
            job_store,
            _heartbeat_registration: heartbeat_registration,
            _worker_lease: worker_lease,
            heartbeat_sender,
            heartbeat_thread: std::sync::Mutex::new(Some(heartbeat_thread)),
            inventory_thread: std::sync::Mutex::new(Some(inventory_thread)),
        }))
    }

    /// Return the latest cached snapshot as JSON. This does not perform I/O.
    pub fn snapshot_json(&self) -> Result<String, String> {
        let snapshot = self
            .snapshot
            .read()
            .map_err(|_| "worker snapshot lock is poisoned".to_owned())?;
        serde_json::to_string(&*snapshot)
            .map_err(|error| format!("cannot serialize worker snapshot: {error}"))
    }

    /// Return recent durable events. The result is bounded to avoid large IPC
    /// responses and SQLite work on the GTK main thread.
    pub fn recent_events_json(&self, limit: usize) -> Result<String, String> {
        self.event_store.recent_json(limit.min(EVENT_HISTORY_LIMIT))
    }

    /// Return a bounded list of durable jobs without performing disk I/O.
    pub fn list_jobs_json(&self, limit: usize) -> Result<String, String> {
        let jobs = self.job_store.list(limit.min(200))?;
        serde_json::to_string(&jobs).map_err(|error| format!("cannot serialize jobs: {error}"))
    }

    /// Return one durable job record as JSON.
    pub fn get_job_json(&self, id: &str) -> Result<String, String> {
        let job = self.job_store.get(id)?;
        serde_json::to_string(&job).map_err(|error| format!("cannot serialize job: {error}"))
    }

    /// Return the append-only transition history for one job.
    pub fn job_transitions_json(&self, id: &str) -> Result<String, String> {
        let transitions: Vec<JobTransition> = self.job_store.transitions(id)?;
        serde_json::to_string(&transitions)
            .map_err(|error| format!("cannot serialize job history: {error}"))
    }

    /// Inspect only the exact artifact paths recorded in this job's manifest,
    /// then persist the metadata-only result as immutable report history.
    pub fn inspect_job_artifacts_json(&self, job_id: &str) -> Result<String, String> {
        // Confirm the job exists before treating an empty manifest as a valid inspection.
        self.job_store.get(job_id)?;
        let artifacts = self.job_store.list_artifacts(job_id)?;
        let report = inspect_manifest(job_id, &artifacts);
        let timestamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|error| error.to_string())?
            .as_millis();
        let report_id = format!(
            "artifact-inspection-{timestamp}-{}-{}",
            std::process::id(),
            INSPECTION_REPORT_SEQUENCE.fetch_add(1, Ordering::Relaxed)
        );
        let stored = self
            .job_store
            .append_artifact_inspection_report(&report_id, job_id, &report)?;

        let mut event = NewAuditEvent::new(
            "INFO",
            "recovery",
            "recovery.artifacts.inspected",
            "Recorded a read-only metadata inspection report for a job's manifest artifacts",
        );
        event.context = json!({
            "job_id": job_id,
            "report_id": report_id,
            "artifact_count": artifacts.len(),
            "api_version": report.api_version
        });
        append_event(&self.event_store, event);

        serde_json::to_string(&stored)
            .map_err(|error| format!("cannot serialize stored artifact inspection report: {error}"))
    }

    /// Return bounded append-only artifact inspection history for one job.
    pub fn artifact_inspection_reports_json(
        &self,
        job_id: &str,
        limit: usize,
    ) -> Result<String, String> {
        self.job_store.get(job_id)?;
        let reports = self
            .job_store
            .list_artifact_inspection_reports(job_id, limit)?;
        serde_json::to_string(&reports)
            .map_err(|error| format!("cannot serialize artifact inspection history: {error}"))
    }

    /// Build a read-only recovery plan from durable jobs and the cached inventory.
    /// This does not change job state or authorize disk operations.
    /// Re-checks current artifact metadata on every read so a durable report
    /// cannot silently outlive a replaced or modified artifact.
    pub fn recovery_plan_json(&self) -> Result<String, String> {
        let inventory = self
            .snapshot
            .read()
            .map_err(|_| "worker snapshot lock is poisoned".to_owned())?
            .inventory
            .clone();
        let jobs = self.job_store.list(200)?;
        let mut manifests = HashMap::new();
        let mut reports = HashMap::new();
        let mut live_inspections: HashMap<String, ArtifactInspectionReport> = HashMap::new();

        for job in jobs
            .iter()
            .filter(|job| job.state.requires_reconciliation())
        {
            let artifacts = self.job_store.list_artifacts(&job.id).map_err(|error| {
                format!("cannot load artifact manifest for job {}: {error}", job.id)
            })?;
            let live_inspection = inspect_manifest(&job.id, &artifacts);
            live_inspections.insert(job.id.clone(), live_inspection);
            manifests.insert(job.id.clone(), artifacts);

            let latest_report = self
                .job_store
                .list_artifact_inspection_reports(&job.id, 1)
                .map_err(|error| {
                    format!(
                        "cannot load artifact inspection history for job {}: {error}",
                        job.id
                    )
                })?
                .into_iter()
                .next();
            if let Some(report) = latest_report {
                reports.insert(job.id.clone(), report);
            }
        }

        let plan = RecoveryCoordinator::build_with_live_inspections(
            &jobs,
            inventory.as_ref(),
            &manifests,
            &reports,
            &live_inspections,
        );

        persist_changed_artifact_observations(
            &self.job_store,
            &self.event_store,
            &plan,
            &live_inspections,
            &reports,
        )?;
        persist_recovery_disposition_observations(
            &self.job_store,
            &self.event_store,
            &plan,
            inventory.as_ref(),
            &reports,
        )?;

        serde_json::to_string(&plan)
            .map_err(|error| format!("cannot serialize recovery plan: {error}"))
    }

    /// Return the last durable worker heartbeat.
    pub fn worker_heartbeat_json(&self) -> Result<String, String> {
        let heartbeat: Option<WorkerHeartbeat> = self.job_store.worker_heartbeat()?;
        serde_json::to_string(&heartbeat)
            .map_err(|error| format!("cannot serialize worker heartbeat: {error}"))
    }

    /// Queue an asynchronous inventory refresh.
    pub fn request_refresh(&self) -> Result<(), String> {
        let sender = self
            .refresh_sender
            .as_ref()
            .ok_or_else(|| "worker inventory thread is shutting down".to_owned())?;
        match sender.try_send(()) {
            Ok(()) | Err(mpsc::TrySendError::Full(())) => Ok(()),
            Err(mpsc::TrySendError::Disconnected(())) => {
                Err("worker inventory thread is unavailable".to_owned())
            }
        }
    }
}

/// Update the externally visible heartbeat health independently of inventory status.
fn update_heartbeat_status(snapshot: &RwLock<WorkerSnapshot>, status: &'static str) {
    if let Ok(mut current) = snapshot.write() {
        current.heartbeat_status = status;
    }
}

/// Retry audit delivery for every durable worker-restart interruption.
/// Each job/transition pair is idempotent, so a failed append is retried on the
/// next worker start without duplicating an already persisted observation.
fn persist_restart_interruption_events(
    job_store: &JobStore,
    event_store: &EventStore,
) -> Result<usize, String> {
    let transitions = job_store.restart_interruption_transitions()?;
    let mut appended = 0;
    for transition in transitions {
        let mut event = NewAuditEvent::new(
            "WARN",
            "jobs",
            "jobs.interrupted_on_worker_restart",
            "Job was interrupted by worker restart; reconciliation is required before resuming",
        );
        event.job_id = Some(transition.job_id);
        event.context = json!({
            "transition_sequence": transition.sequence,
            "from_state": transition.from_state,
            "to_state": transition.to_state,
            "timestamp_ms": transition.timestamp_ms
        });
        if event_store.append_if_context_changed_for_job_code(event)? {
            appended += 1;
        }
    }
    Ok(appended)
}

/// Persist a fresh metadata-only observation when the latest durable
/// artifact report no longer matches the filesystem. This never mutates the
/// artifact and never upgrades the recovery disposition.
fn persist_changed_artifact_observations(
    job_store: &JobStore,
    event_store: &EventStore,
    plan: &super::recovery_coordinator::RecoveryPlan,
    live_inspections: &HashMap<String, ArtifactInspectionReport>,
    previous_reports: &HashMap<String, super::job_store::ArtifactInspectionReportRecord>,
) -> Result<(), String> {
    for entry in plan.entries.iter().filter(|entry| {
        entry.artifact_inspection.state == ArtifactInspectionState::ChangedSinceInspection
    }) {
        let Some(live_report) = live_inspections.get(&entry.job_id) else {
            continue;
        };
        let timestamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|error| error.to_string())?
            .as_millis();
        let report_id = format!(
            "artifact-inspection-{timestamp}-{}-{}",
            std::process::id(),
            INSPECTION_REPORT_SEQUENCE.fetch_add(1, Ordering::Relaxed)
        );
        let stored =
            job_store.append_artifact_inspection_report(&report_id, &entry.job_id, live_report)?;

        let mut event = NewAuditEvent::new(
            "WARN",
            "recovery",
            "recovery.artifacts.changed_since_inspection",
            "Artifact metadata changed since the previous durable inspection; a fresh metadata observation was recorded",
        );
        event.job_id = Some(entry.job_id.clone());
        event.context = json!({
            "previous_report_id": previous_reports.get(&entry.job_id).map(|report| report.id.as_str()),
            "new_report_id": stored.id,
            "manifest_artifact_count": entry.artifact_inspection.manifest_artifact_count,
            "previously_inspected_artifact_count": entry.artifact_inspection.inspected_artifact_count,
            "reason": entry.artifact_inspection.reasons
        });
        append_event(event_store, event);
    }
    Ok(())
}

/// Append an audit event only when a job's recovery assessment changes.
/// Repeated GetRecoveryPlan calls therefore remain idempotent while every
/// distinct disposition/evidence summary remains traceable in durable history.
fn persist_recovery_disposition_observations(
    job_store: &JobStore,
    event_store: &EventStore,
    plan: &super::recovery_coordinator::RecoveryPlan,
    inventory: Option<&MachineInventory>,
    baseline_reports: &HashMap<String, super::job_store::ArtifactInspectionReportRecord>,
) -> Result<(), String> {
    const EVENT_CODE: &str = "recovery.disposition.changed";

    for entry in &plan.entries {
        let job = job_store.get(&entry.job_id)?;
        let transitions = job_store.transitions(&entry.job_id)?;
        let latest_transition = transitions
            .iter()
            .max_by_key(|transition| transition.sequence);
        let latest_report = job_store
            .list_artifact_inspection_reports(&entry.job_id, 1)?
            .into_iter()
            .next();
        let baseline_report = baseline_reports.get(&entry.job_id);

        let machine = inventory.and_then(|snapshot| {
            snapshot
                .machines
                .iter()
                .find(|machine| machine.id == entry.machine_id)
        });
        let disk =
            machine.and_then(|machine| machine.disks.iter().find(|disk| disk.id == entry.disk_id));
        let source_path_matches = disk
            .and_then(|disk| disk.attachment.source.as_deref())
            .is_some_and(|source| source == job.source_path.as_str());

        // Store identifiers and comparison outcomes, never raw source paths or
        // source fingerprints. These references make the assessment auditable
        // without copying sensitive machine or filesystem details into events.
        let context = json!({
            "disposition": entry.disposition,
            "reasons": entry.reasons,
            "artifact_inspection": entry.artifact_inspection,
            "job_evidence": {
                "state": job.state,
                "updated_at_ms": job.updated_at_ms,
                "transition_count": transitions.len(),
                "latest_transition": latest_transition.map(|transition| json!({
                    "sequence": transition.sequence,
                    "from_state": transition.from_state,
                    "to_state": transition.to_state,
                    "timestamp_ms": transition.timestamp_ms
                }))
            },
            "artifact_report_evidence": {
                "baseline_report_id": baseline_report.map(|report| report.id.as_str()),
                "baseline_inspected_at_ms": baseline_report.map(|report| report.inspected_at_ms),
                "latest_persisted_report_id": latest_report
                    .as_ref()
                    .map(|report| report.id.as_str()),
                "latest_persisted_inspected_at_ms": latest_report
                    .as_ref()
                    .map(|report| report.inspected_at_ms),
                "latest_persisted_api_version": latest_report.as_ref().and_then(|report| {
                    report
                        .report
                        .get("api_version")
                        .and_then(serde_json::Value::as_u64)
                })
            },
            "inventory_evidence": {
                "connection_uri": inventory.map(|snapshot| snapshot.connection_uri.as_str()),
                "machine_found": machine.is_some(),
                "machine_active": machine.map(|machine| machine.active),
                "machine_persistent": machine.and_then(|machine| machine.persistent),
                "machine_trust": machine.map(|machine| machine.trust),
                "disk_found": disk.is_some(),
                "disk_declared_candidate": disk.map(|disk| disk.declared_candidate),
                "source_path_matches": source_path_matches
            }
        });
        let mut event = NewAuditEvent::new(
            "WARN",
            "recovery",
            EVENT_CODE,
            "Recovery disposition or its supporting evidence changed; the new read-only assessment was recorded",
        );
        event.job_id = Some(entry.job_id.clone());
        event.machine_id = Some(entry.machine_id.clone());
        event.disk_id = Some(entry.disk_id.clone());
        event.context = context;
        event_store.append_if_context_changed_for_job_code(event)?;
    }
    Ok(())
}

fn refresh_inventory(
    service: &MachineInventoryService<ReadOnlyLibvirtProvider>,
    snapshot: &RwLock<WorkerSnapshot>,
    event_store: &EventStore,
) {
    let result = service.refresh();
    let refreshed_at = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .map(|duration| duration.as_secs());

    match result {
        Ok(inventory) => {
            let inventory_changed = snapshot
                .read()
                .map(|current| {
                    if current.status != "ready" {
                        return true;
                    }
                    current
                        .inventory
                        .as_ref()
                        .map(|previous| {
                            match (
                                serde_json::to_value(previous),
                                serde_json::to_value(&inventory),
                            ) {
                                (Ok(previous), Ok(refreshed)) => previous != refreshed,
                                _ => true,
                            }
                        })
                        .unwrap_or(true)
                })
                .unwrap_or(true);
            let machine_count = inventory.machines.len();
            let candidate_count = inventory
                .machines
                .iter()
                .flat_map(|machine| machine.disks.iter())
                .filter(|disk| disk.declared_candidate)
                .count();
            let issue_count = inventory.issues.len();

            if let Ok(mut current) = snapshot.write() {
                current.last_refresh_unix_seconds = refreshed_at;
                current.status = "ready";
                current.inventory = Some(inventory);
                current.last_error = None;
            }

            if inventory_changed {
                let mut event = NewAuditEvent::new(
                    "INFO",
                    "discovery",
                    "inventory.changed",
                    "GNOME Boxes inventory changed or completed its first refresh",
                );
                event.context = json!({
                    "machine_count": machine_count,
                    "declared_qcow2_candidate_count": candidate_count,
                    "discovery_issue_count": issue_count
                });
                append_event(event_store, event);
            }
        }
        Err(error) => {
            let should_log = snapshot
                .read()
                .map(|current| {
                    current.status != "degraded"
                        || current.last_error.as_deref() != Some(error.as_str())
                })
                .unwrap_or(true);
            if let Ok(mut current) = snapshot.write() {
                current.last_refresh_unix_seconds = refreshed_at;
                current.status = "degraded";
                current.last_error = Some(error.clone());
                // Preserve the last known good inventory on transient failures.
            }

            if should_log {
                let mut event = NewAuditEvent::new(
                    "WARN",
                    "discovery",
                    "inventory.refresh.failed",
                    "GNOME Boxes inventory refresh failed; last known inventory was preserved",
                );
                event.context = json!({
                    "error": truncate(&error, 2048)
                });
                append_event(event_store, event);
            }
        }
    }
}

fn run_refresh_loop(mut refresh: impl FnMut(), receiver: mpsc::Receiver<()>, interval: Duration) {
    loop {
        refresh();
        match receiver.recv_timeout(interval) {
            Ok(()) | Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }
}

fn append_event(event_store: &EventStore, event: NewAuditEvent) {
    if let Err(error) = event_store.append(event) {
        eprintln!("Boxes Image Optimizer could not persist an audit event: {error}");
    }
}

fn truncate(value: &str, max_bytes: usize) -> String {
    if value.len() <= max_bytes {
        return value.to_owned();
    }
    let mut end = max_bytes;
    while !value.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…", &value[..end])
}

#[cfg(test)]
mod tests {
    use super::super::jobs::JobState;
    use super::*;

    #[test]
    fn refresh_loop_stops_when_sender_is_dropped() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let (sender, receiver) = mpsc::channel();
        let refresh_count = Arc::new(AtomicUsize::new(0));
        let count_for_thread = Arc::clone(&refresh_count);
        drop(sender);

        let handle = thread::spawn(move || {
            run_refresh_loop(
                || {
                    count_for_thread.fetch_add(1, Ordering::Relaxed);
                },
                receiver,
                Duration::from_secs(30),
            );
        });

        handle.join().unwrap();
        assert_eq!(refresh_count.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn refresh_loop_processes_queued_refresh_before_stopping() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let (sender, receiver) = mpsc::channel();
        let refresh_count = Arc::new(AtomicUsize::new(0));
        let count_for_thread = Arc::clone(&refresh_count);
        sender.send(()).unwrap();
        drop(sender);

        let handle = thread::spawn(move || {
            run_refresh_loop(
                || {
                    count_for_thread.fetch_add(1, Ordering::Relaxed);
                },
                receiver,
                Duration::from_secs(30),
            );
        });

        handle.join().unwrap();
        assert_eq!(refresh_count.load(Ordering::Relaxed), 2);
    }

    #[test]
    fn heartbeat_registration_guard_clears_durable_record_on_drop() {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "boxes-worker-heartbeat-guard-{}-{nonce}",
            std::process::id()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let database = root.join("jobs.sqlite3");
        let job_store = Arc::new(JobStore::open(&database).unwrap());
        let instance_id = "heartbeat-guard-test";
        job_store
            .register_worker_heartbeat(instance_id, std::process::id())
            .unwrap();

        let registration = WorkerHeartbeatRegistration {
            job_store: Arc::clone(&job_store),
            instance_id: instance_id.to_owned(),
        };
        assert!(job_store.worker_heartbeat().unwrap().is_some());

        drop(registration);

        assert!(job_store.worker_heartbeat().unwrap().is_none());
        drop(job_store);
        for suffix in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{}{suffix}", database.display()));
        }
        let _ = std::fs::remove_dir(&root);
    }

    #[test]
    fn restart_audit_event_is_retried_after_store_reopen_without_duplicates() {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "boxes-worker-restart-audit-{}-{nonce}",
            std::process::id()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let jobs_path = root.join("jobs.sqlite3");
        let events_path = root.join("events.sqlite3");

        {
            let jobs = JobStore::open(&jobs_path).unwrap();
            let _events = EventStore::open(&events_path).unwrap();
            jobs.create_queued("restart-audit-job", "m", "d", "/d", "fp")
                .unwrap();
            jobs.transition("restart-audit-job", JobState::Validating, None)
                .unwrap();
            assert_eq!(jobs.interrupt_active_jobs_after_restart().unwrap(), 1);
            // Simulate a crash or failed audit write after the durable state change:
            // no restart event is appended before both stores are closed.
        }

        {
            let jobs = JobStore::open(&jobs_path).unwrap();
            let events = EventStore::open(&events_path).unwrap();
            assert_eq!(
                jobs.get("restart-audit-job").unwrap().state,
                JobState::Interrupted
            );
            assert!(events.list_recent(10).unwrap().is_empty());

            assert_eq!(
                persist_restart_interruption_events(&jobs, &events).unwrap(),
                1
            );
            let persisted = events.list_recent(10).unwrap();
            assert_eq!(persisted.len(), 1);
            assert_eq!(persisted[0].code, "jobs.interrupted_on_worker_restart");
            assert_eq!(persisted[0].job_id.as_deref(), Some("restart-audit-job"));
            assert_eq!(persisted[0].context["transition_sequence"], 3);

            assert_eq!(
                persist_restart_interruption_events(&jobs, &events).unwrap(),
                0
            );
            assert_eq!(events.list_recent(10).unwrap().len(), 1);
        }

        for database in [&jobs_path, &events_path] {
            for suffix in ["", "-wal", "-shm"] {
                let _ = std::fs::remove_file(format!("{}{suffix}", database.display()));
            }
        }
        let _ = std::fs::remove_dir(&root);
    }

    #[test]
    fn heartbeat_status_updates_are_visible_and_recoverable() {
        let snapshot = RwLock::new(WorkerSnapshot::default());
        update_heartbeat_status(&snapshot, "ownership_lost");
        assert_eq!(snapshot.read().unwrap().heartbeat_status, "ownership_lost");
        update_heartbeat_status(&snapshot, "error");
        assert_eq!(snapshot.read().unwrap().heartbeat_status, "error");
        update_heartbeat_status(&snapshot, "healthy");
        assert_eq!(snapshot.read().unwrap().heartbeat_status, "healthy");
    }

    #[test]
    fn initial_snapshot_exposes_versioned_starting_state() {
        let snapshot = WorkerSnapshot::default();
        let json = serde_json::to_value(snapshot).unwrap();

        assert_eq!(json["api_version"], WORKER_API_VERSION);
        assert_eq!(json["status"], "starting");
        assert_eq!(json["heartbeat_status"], "starting");
        assert!(json["inventory"].is_null());
        assert!(json["last_error"].is_null());
    }

    #[test]
    fn changed_artifact_is_audited_and_reinspection_survives_store_reopen() {
        use super::super::artifact_inspection::{ArtifactKind, inspect_manifest};
        use super::super::job_store::JobStore;
        use super::super::recovery_coordinator::{
            ArtifactInspectionState, RecoveryCoordinator, RecoveryDisposition,
        };
        use std::collections::HashMap;
        use std::fs;
        use std::path::PathBuf;
        use std::time::{SystemTime, UNIX_EPOCH};

        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "boxes-worker-recovery-integration-{}-{nonce}",
            std::process::id()
        ));
        fs::create_dir_all(&root).unwrap();
        let jobs_path = root.join("jobs.sqlite3");
        let events_path = root.join("events.sqlite3");
        let artifact_path = root.join("isolated-backup.qcow2");
        fs::write(&artifact_path, b"fixture-before").unwrap();

        let job_id = format!("diagnostic-integration-{}-{nonce}", std::process::id());
        let job_store = JobStore::open(&jobs_path).unwrap();
        let event_store = EventStore::open(&events_path).unwrap();
        job_store
            .create_queued(
                &job_id,
                "diagnostic-machine",
                "diagnostic-disk",
                "diagnostic://no-image-access",
                "diagnostic-only",
            )
            .unwrap();
        job_store
            .transition(&job_id, JobState::Validating, Some("integration fixture"))
            .unwrap();
        job_store
            .transition(&job_id, JobState::Preparing, Some("integration fixture"))
            .unwrap();
        assert_eq!(job_store.interrupt_active_jobs_after_restart().unwrap(), 1);

        job_store
            .register_artifact(
                "isolated-backup",
                &job_id,
                ArtifactKind::Backup,
                artifact_path.to_str().unwrap(),
            )
            .unwrap();
        let manifest = job_store.list_artifacts(&job_id).unwrap();
        let initial_report = inspect_manifest(&job_id, &manifest);
        job_store
            .append_artifact_inspection_report("report-before-change", &job_id, &initial_report)
            .unwrap();

        // Change only the isolated fixture's metadata/content length. No VM
        // image or GNOME Boxes path is referenced by this test.
        fs::write(&artifact_path, b"fixture-after-metadata-change").unwrap();
        let live_report = inspect_manifest(&job_id, &manifest);
        let jobs = job_store.list(20).unwrap();
        let durable_reports = job_store
            .list_artifact_inspection_reports(&job_id, 1)
            .unwrap();
        let mut manifests = HashMap::new();
        manifests.insert(job_id.clone(), manifest.clone());
        let mut previous_reports = HashMap::new();
        previous_reports.insert(job_id.clone(), durable_reports[0].clone());
        let mut live_inspections = HashMap::new();
        live_inspections.insert(job_id.clone(), live_report.clone());

        let plan = RecoveryCoordinator::build_with_live_inspections(
            &jobs,
            None,
            &manifests,
            &previous_reports,
            &live_inspections,
        );
        assert_eq!(
            plan.entries[0].artifact_inspection.state,
            ArtifactInspectionState::ChangedSinceInspection
        );
        assert_eq!(
            plan.entries[0].disposition,
            RecoveryDisposition::InventoryUnavailable
        );
        assert_ne!(
            plan.entries[0].disposition,
            RecoveryDisposition::EvidenceConsistentAwaitingCoordinator
        );
        assert_eq!(
            fs::read(&artifact_path).unwrap(),
            b"fixture-after-metadata-change"
        );

        persist_changed_artifact_observations(
            &job_store,
            &event_store,
            &plan,
            &live_inspections,
            &previous_reports,
        )
        .unwrap();
        persist_recovery_disposition_observations(
            &job_store,
            &event_store,
            &plan,
            None,
            &previous_reports,
        )
        .unwrap();
        // Re-reading an unchanged assessment must not create duplicate audit entries.
        persist_recovery_disposition_observations(
            &job_store,
            &event_store,
            &plan,
            None,
            &previous_reports,
        )
        .unwrap();
        let disposition_events = event_store
            .list_recent(20)
            .unwrap()
            .into_iter()
            .filter(|event| {
                event.code == "recovery.disposition.changed"
                    && event.job_id.as_deref() == Some(job_id.as_str())
            })
            .count();
        assert_eq!(disposition_events, 1);

        let reports_after_change = job_store
            .list_artifact_inspection_reports(&job_id, 10)
            .unwrap();
        assert_eq!(reports_after_change.len(), 2);
        assert_ne!(reports_after_change[0].id, reports_after_change[1].id);

        let disposition_event = event_store
            .list_recent(20)
            .unwrap()
            .into_iter()
            .find(|event| {
                event.code == "recovery.disposition.changed"
                    && event.job_id.as_deref() == Some(job_id.as_str())
            })
            .unwrap();
        let job_evidence = &disposition_event.context["job_evidence"];
        assert_eq!(job_evidence["state"], "interrupted");
        assert_eq!(job_evidence["latest_transition"]["to_state"], "interrupted");
        assert_eq!(job_evidence["latest_transition"]["sequence"], 4);

        let report_evidence = &disposition_event.context["artifact_report_evidence"];
        assert_eq!(
            report_evidence["baseline_report_id"],
            "report-before-change"
        );
        assert_eq!(
            report_evidence["latest_persisted_report_id"],
            reports_after_change[0].id
        );

        let inventory_evidence = &disposition_event.context["inventory_evidence"];
        assert!(!inventory_evidence["machine_found"].as_bool().unwrap());
        assert!(!inventory_evidence["source_path_matches"].as_bool().unwrap());

        let events = event_store.list_recent(10).unwrap();
        assert!(events.iter().any(|event| {
            event.code == "recovery.artifacts.changed_since_inspection"
                && event.job_id.as_deref() == Some(job_id.as_str())
        }));

        drop(job_store);
        drop(event_store);

        // Reopen both durable stores as a worker restart would.
        let reopened_jobs = JobStore::open(&jobs_path).unwrap();
        let reopened_events = EventStore::open(&events_path).unwrap();
        let reopened_reports = reopened_jobs
            .list_artifact_inspection_reports(&job_id, 1)
            .unwrap();
        assert_eq!(reopened_reports.len(), 1);
        let mut reopened_previous = HashMap::new();
        reopened_previous.insert(job_id.clone(), reopened_reports[0].clone());
        let reopened_live =
            inspect_manifest(&job_id, &reopened_jobs.list_artifacts(&job_id).unwrap());
        let mut reopened_live_map = HashMap::new();
        reopened_live_map.insert(job_id.clone(), reopened_live);
        let reopened_plan = RecoveryCoordinator::build_with_live_inspections(
            &reopened_jobs.list(20).unwrap(),
            None,
            &manifests,
            &reopened_previous,
            &reopened_live_map,
        );
        assert_eq!(
            reopened_plan.entries[0].artifact_inspection.state,
            ArtifactInspectionState::MetadataOnly
        );
        assert_eq!(reopened_plan.entries[0].job_id, job_id);
        assert_eq!(
            reopened_plan.entries[0].disposition,
            RecoveryDisposition::InventoryUnavailable
        );
        assert_ne!(
            reopened_plan.entries[0].disposition,
            RecoveryDisposition::EvidenceConsistentAwaitingCoordinator
        );
        assert_eq!(
            reopened_jobs.get(&job_id).unwrap().state,
            JobState::Interrupted
        );
        assert_eq!(
            fs::read(&artifact_path).unwrap(),
            b"fixture-after-metadata-change"
        );
        assert!(
            reopened_events
                .list_recent(10)
                .unwrap()
                .iter()
                .any(|event| { event.code == "recovery.artifacts.changed_since_inspection" })
        );
        persist_recovery_disposition_observations(
            &reopened_jobs,
            &reopened_events,
            &reopened_plan,
            None,
            &reopened_previous,
        )
        .unwrap();
        persist_recovery_disposition_observations(
            &reopened_jobs,
            &reopened_events,
            &reopened_plan,
            None,
            &reopened_previous,
        )
        .unwrap();
        let reopened_disposition_events = reopened_events
            .list_recent(20)
            .unwrap()
            .into_iter()
            .filter(|event| {
                event.code == "recovery.disposition.changed"
                    && event.job_id.as_deref() == Some(job_id.as_str())
            })
            .count();
        assert_eq!(reopened_disposition_events, 2);

        let reopened_disposition_event = reopened_events
            .list_recent(20)
            .unwrap()
            .into_iter()
            .find(|event| {
                event.code == "recovery.disposition.changed"
                    && event.job_id.as_deref() == Some(job_id.as_str())
            })
            .unwrap();
        let reopened_report_evidence =
            &reopened_disposition_event.context["artifact_report_evidence"];
        assert_eq!(
            reopened_report_evidence["baseline_report_id"],
            reopened_reports[0].id
        );
        assert_eq!(
            reopened_report_evidence["latest_persisted_report_id"],
            reopened_reports[0].id
        );

        drop(reopened_jobs);
        drop(reopened_events);
        let _ = fs::remove_file(&artifact_path);
        for database in [&jobs_path, &events_path] {
            let _ = fs::remove_file(database);
            let _ = fs::remove_file(PathBuf::from(format!("{}-wal", database.display())));
            let _ = fs::remove_file(PathBuf::from(format!("{}-shm", database.display())));
        }
        let _ = fs::remove_dir(&root);
    }

    #[test]
    fn truncate_preserves_utf8_boundaries() {
        let value = "é".repeat(8);
        let truncated = truncate(&value, 5);
        assert!(truncated.len() <= 8);
        assert!(truncated.ends_with('…'));
    }
}
