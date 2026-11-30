//! Non-blocking GTK-side client for the independent worker session D-Bus API.

use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::Duration;

use serde::Deserialize;
use zbus::blocking::{Connection, Proxy};

const BUS_NAME: &str = "io.github.sprioletta.BoxesImageOptimizer.Worker";
const OBJECT_PATH: &str = "/io/github/sprioletta/BoxesImageOptimizer/Worker";
const INTERFACE_NAME: &str = "io.github.sprioletta.BoxesImageOptimizer.Worker1";
const EXPECTED_API_VERSION: u32 = 1;

#[derive(Debug)]
pub(super) enum ClientCommand {
    Refresh,
    LoadEvents,
    LoadJobs,
    LoadJob(String),
    LoadRecoveryPlan,
}

#[derive(Debug)]
pub(super) enum ClientEvent {
    Snapshot(WorkerSnapshot),
    Events(Vec<AuditEvent>),
    EventsUnavailable(String),
    Jobs(Vec<JobRecord>),
    JobsUnavailable(String),
    JobDetail(JobRecord, Vec<JobTransition>),
    JobDetailUnavailable(String),
    RecoveryPlan(RecoveryPlan),
    RecoveryPlanUnavailable(String),
    Unavailable(String),
}

#[derive(Debug, Deserialize)]
pub(super) struct AuditEvent {
    pub sequence: i64,
    pub timestamp_unix_millis: i64,
    pub severity: String,
    pub component: String,
    pub code: String,
    pub message: String,
    pub job_id: Option<String>,
    pub machine_id: Option<String>,
    pub disk_id: Option<String>,
    pub stage: Option<String>,
    pub duration_ms: Option<u64>,
    pub context: serde_json::Value,
    pub redaction_version: u32,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub(super) struct JobRecord {
    pub id: String,
    pub machine_id: String,
    pub disk_id: String,
    pub source_path: String,
    pub fingerprint: String,
    pub state: String,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
    pub error: Option<String>,
}

#[derive(Debug, Deserialize)]
pub(super) struct JobTransition {
    pub sequence: i64,
    pub from_state: Option<String>,
    pub to_state: String,
    pub timestamp_ms: i64,
    pub detail: Option<String>,
}

#[derive(Debug, Deserialize)]
pub(super) struct RecoveryPlan {
    pub api_version: u32,
    pub entries: Vec<RecoveryPlanEntry>,
}

#[derive(Debug, Deserialize)]
pub(super) struct RecoveryPlanEntry {
    pub job_id: String,
    pub machine_id: String,
    pub disk_id: String,
    pub state: String,
    pub disposition: String,
    pub reasons: Vec<String>,
    pub artifact_inspection: ArtifactInspectionSummary,
}

#[derive(Debug, Deserialize)]
pub(super) struct ArtifactInspectionSummary {
    pub state: String,
    pub manifest_artifact_count: usize,
    pub inspected_artifact_count: usize,
    pub inspected_at_ms: Option<i64>,
    pub reasons: Vec<String>,
}

#[derive(Debug, Deserialize)]
pub(super) struct WorkerSnapshot {
    pub api_version: u32,
    pub status: String,
    pub last_refresh_unix_seconds: Option<u64>,
    pub inventory: Option<MachineInventory>,
    pub last_error: Option<String>,
}

#[derive(Debug, Deserialize)]
pub(super) struct MachineInventory {
    pub connection_uri: String,
    pub machines: Vec<Machine>,
    pub issues: Vec<DiscoveryIssue>,
}

#[derive(Debug, Deserialize)]
pub(super) struct Machine {
    pub id: String,
    pub name: String,
    pub active: bool,
    pub persistent: Option<bool>,
    pub trust: String,
    pub disks: Vec<MachineDisk>,
}

#[derive(Debug, Deserialize)]
pub(super) struct MachineDisk {
    pub id: String,
    pub attachment: DiskAttachment,
    pub declared_candidate: bool,
}

#[derive(Debug, Deserialize)]
pub(super) struct DiskAttachment {
    pub source_type: String,
    pub source: Option<String>,
    pub device_type: String,
    pub target_device: Option<String>,
    pub target_bus: Option<String>,
    pub driver_format: Option<String>,
    pub read_only: bool,
}

#[derive(Debug, Deserialize)]
pub(super) struct DiscoveryIssue {
    pub domain_name: Option<String>,
    pub message: String,
}

/// Start a dedicated D-Bus client thread. All blocking D-Bus calls stay off
/// the GTK main thread; the UI receives typed snapshots through a channel.
pub(super) fn spawn_client() -> (Receiver<ClientEvent>, Sender<ClientCommand>) {
    let (event_sender, event_receiver) = mpsc::channel();
    let (command_sender, command_receiver) = mpsc::channel();

    thread::Builder::new()
        .name("boxes-worker-dbus-client".to_owned())
        .spawn(move || client_loop(event_sender, command_receiver))
        .expect("failed to start worker D-Bus client thread");

    (event_receiver, command_sender)
}

fn client_loop(events: Sender<ClientEvent>, commands: Receiver<ClientCommand>) {
    loop {
        let connection = match Connection::session() {
            Ok(connection) => connection,
            Err(error) => {
                let _ = events.send(ClientEvent::Unavailable(format!(
                    "Cannot connect to the user session D-Bus: {error}"
                )));
                if wait_or_refresh(&commands, Duration::from_secs(3)) {
                    continue;
                }
                return;
            }
        };

        let proxy = match Proxy::new(&connection, BUS_NAME, OBJECT_PATH, INTERFACE_NAME) {
            Ok(proxy) => proxy,
            Err(error) => {
                let _ = events.send(ClientEvent::Unavailable(format!(
                    "Worker service is not available: {error}"
                )));
                if wait_or_refresh(&commands, Duration::from_secs(3)) {
                    continue;
                }
                return;
            }
        };

        loop {
            match read_snapshot(&proxy) {
                Ok(snapshot) => {
                    if events.send(ClientEvent::Snapshot(snapshot)).is_err() {
                        return;
                    }
                }
                Err(error) => {
                    let _ = events.send(ClientEvent::Unavailable(error));
                    break;
                }
            }

            match commands.recv_timeout(Duration::from_secs(5)) {
                Ok(ClientCommand::Refresh) => {
                    if let Err(error) = proxy.call::<_, _, ()>("Refresh", &()) {
                        let _ = events.send(ClientEvent::Unavailable(format!(
                            "Could not request an inventory refresh: {error}"
                        )));
                        break;
                    }
                    thread::sleep(Duration::from_secs(1));
                }
                Ok(ClientCommand::LoadJobs) => {
                    let json: String = match proxy.call("ListJobs", &(100u16,)) {
                        Ok(json) => json,
                        Err(error) => {
                            let _ = events.send(ClientEvent::JobsUnavailable(format!(
                                "Could not load persistent jobs: {error}"
                            )));
                            continue;
                        }
                    };
                    match serde_json::from_str::<Vec<JobRecord>>(&json) {
                        Ok(jobs) => {
                            if events.send(ClientEvent::Jobs(jobs)).is_err() {
                                return;
                            }
                        }
                        Err(error) => {
                            let _ = events.send(ClientEvent::JobsUnavailable(format!(
                                "Worker returned invalid job data: {error}"
                            )));
                        }
                    }
                }
                Ok(ClientCommand::LoadJob(id)) => {
                    let record_json: String = match proxy.call("GetJob", &(id.as_str(),)) {
                        Ok(json) => json,
                        Err(error) => {
                            let _ = events.send(ClientEvent::JobDetailUnavailable(format!(
                                "Could not load job {id}: {error}"
                            )));
                            continue;
                        }
                    };
                    let history_json: String =
                        match proxy.call("ListJobTransitions", &(id.as_str(),)) {
                            Ok(json) => json,
                            Err(error) => {
                                let _ = events.send(ClientEvent::JobDetailUnavailable(format!(
                                    "Could not load job history: {error}"
                                )));
                                continue;
                            }
                        };
                    let record = serde_json::from_str::<JobRecord>(&record_json);
                    let history = serde_json::from_str::<Vec<JobTransition>>(&history_json);
                    match (record, history) {
                        (Ok(record), Ok(history)) => {
                            if events
                                .send(ClientEvent::JobDetail(record, history))
                                .is_err()
                            {
                                return;
                            }
                        }
                        (Err(error), _) => {
                            let _ = events.send(ClientEvent::JobDetailUnavailable(format!(
                                "Worker returned invalid job data: {error}"
                            )));
                        }
                        (_, Err(error)) => {
                            let _ = events.send(ClientEvent::JobDetailUnavailable(format!(
                                "Worker returned invalid job history: {error}"
                            )));
                        }
                    }
                }
                Ok(ClientCommand::LoadRecoveryPlan) => {
                    let json: String = match proxy.call("GetRecoveryPlan", &()) {
                        Ok(json) => json,
                        Err(error) => {
                            let _ = events.send(ClientEvent::RecoveryPlanUnavailable(format!(
                                "Could not load the read-only recovery plan: {error}"
                            )));
                            continue;
                        }
                    };
                    match serde_json::from_str::<RecoveryPlan>(&json) {
                        Ok(plan) if plan.api_version == 1 => {
                            if events.send(ClientEvent::RecoveryPlan(plan)).is_err() {
                                return;
                            }
                        }
                        Ok(plan) => {
                            let _ = events.send(ClientEvent::RecoveryPlanUnavailable(format!(
                                "Unsupported recovery plan API version: {}",
                                plan.api_version
                            )));
                        }
                        Err(error) => {
                            let _ = events.send(ClientEvent::RecoveryPlanUnavailable(format!(
                                "Worker returned invalid recovery plan data: {error}"
                            )));
                        }
                    }
                }
                Ok(ClientCommand::LoadEvents) => {
                    let json: String = match proxy.call("ListEvents", &(200u16,)) {
                        Ok(json) => json,
                        Err(error) => {
                            let _ = events.send(ClientEvent::EventsUnavailable(format!(
                                "Could not load persistent event history: {error}"
                            )));
                            continue;
                        }
                    };
                    match serde_json::from_str::<Vec<AuditEvent>>(&json) {
                        Ok(audit_events) => {
                            if events.send(ClientEvent::Events(audit_events)).is_err() {
                                return;
                            }
                        }
                        Err(error) => {
                            let _ = events.send(ClientEvent::EventsUnavailable(format!(
                                "Worker returned invalid event history: {error}"
                            )));
                        }
                    }
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    let json: Result<String, _> = proxy.call("ListJobs", &(100u16,));
                    if let Ok(json) = json {
                        match serde_json::from_str::<Vec<JobRecord>>(&json) {
                            Ok(jobs) => {
                                let _ = events.send(ClientEvent::Jobs(jobs));
                            }
                            Err(error) => {
                                let _ = events.send(ClientEvent::JobsUnavailable(format!(
                                    "Worker returned invalid job data: {error}"
                                )));
                            }
                        }
                    }
                    if let Ok(json) = proxy.call::<_, _, String>("GetRecoveryPlan", &()) {
                        match serde_json::from_str::<RecoveryPlan>(&json) {
                            Ok(plan) if plan.api_version == 1 => {
                                let _ = events.send(ClientEvent::RecoveryPlan(plan));
                            }
                            Ok(plan) => {
                                let _ = events.send(ClientEvent::RecoveryPlanUnavailable(format!(
                                    "Unsupported recovery plan API version: {}",
                                    plan.api_version
                                )));
                            }
                            Err(error) => {
                                let _ = events.send(ClientEvent::RecoveryPlanUnavailable(format!(
                                    "Worker returned invalid recovery plan data: {error}"
                                )));
                            }
                        }
                    }
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => return,
            }
        }

        if wait_or_refresh(&commands, Duration::from_secs(2)) {
            continue;
        }
        return;
    }
}

fn read_snapshot(proxy: &Proxy<'_>) -> Result<WorkerSnapshot, String> {
    let json: String = proxy
        .call("GetSnapshot", &())
        .map_err(|error| format!("Worker snapshot request failed: {error}"))?;

    let snapshot: WorkerSnapshot = serde_json::from_str(&json)
        .map_err(|error| format!("Worker returned an incompatible snapshot: {error}"))?;

    if snapshot.api_version != EXPECTED_API_VERSION {
        return Err(format!(
            "Worker API version {} is incompatible; this application requires version {}",
            snapshot.api_version, EXPECTED_API_VERSION
        ));
    }

    Ok(snapshot)
}

/// Wait before retrying. A refresh command also wakes the retry loop.
fn wait_or_refresh(commands: &Receiver<ClientCommand>, duration: Duration) -> bool {
    match commands.recv_timeout(duration) {
        Ok(ClientCommand::Refresh)
        | Ok(ClientCommand::LoadEvents)
        | Ok(ClientCommand::LoadJobs)
        | Ok(ClientCommand::LoadJob(_))
        | Ok(ClientCommand::LoadRecoveryPlan)
        | Err(mpsc::RecvTimeoutError::Timeout) => true,
        Err(mpsc::RecvTimeoutError::Disconnected) => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deserializes_versioned_read_only_recovery_plan() {
        let json = r#"{
            "api_version": 1,
            "entries": [{
                "job_id": "job-interrupted",
                "machine_id": "machine-1",
                "disk_id": "disk-1",
                "state": "interrupted",
                "disposition": "artifact_inspection_required",
                "reasons": ["artifact inspection is required"],
                "artifact_inspection": {
                    "state": "not_inspected",
                    "manifest_artifact_count": 1,
                    "inspected_artifact_count": 0,
                    "inspected_at_ms": null,
                    "reasons": ["no durable artifact inspection report exists"]
                }
            }]
        }"#;

        let plan: RecoveryPlan = serde_json::from_str(json).unwrap();
        assert_eq!(plan.api_version, 1);
        assert_eq!(plan.entries.len(), 1);
        assert_eq!(plan.entries[0].job_id, "job-interrupted");
        assert_eq!(plan.entries[0].disposition, "artifact_inspection_required");
        assert_eq!(plan.entries[0].artifact_inspection.state, "not_inspected");
        assert_eq!(
            plan.entries[0].artifact_inspection.manifest_artifact_count,
            1
        );
    }

    #[test]
    fn deserializes_persistent_job_and_transition_history() {
        let job = r#"{"id":"diagnostic-1","machine_id":"machine","disk_id":"disk","source_path":"diagnostic://no-image-access","fingerprint":"diagnostic-only","state":"preparing","created_at_ms":1000,"updated_at_ms":2000,"error":null}"#;
        let parsed: JobRecord = serde_json::from_str(job).unwrap();
        assert_eq!(parsed.id, "diagnostic-1");
        assert_eq!(parsed.state, "preparing");

        let history = r#"[{"sequence":1,"job_id":"diagnostic-1","from_state":null,"to_state":"queued","timestamp_ms":1000,"detail":"Job accepted"}]"#;
        let parsed_history: Vec<JobTransition> = serde_json::from_str(history).unwrap();
        assert_eq!(parsed_history.len(), 1);
        assert_eq!(parsed_history[0].to_state, "queued");
        assert_eq!(parsed_history[0].from_state, None);
    }

    #[test]
    fn deserializes_versioned_worker_snapshot_and_boxes_machine() {
        let json = r#"{
            "api_version": 1,
            "status": "ready",
            "last_refresh_unix_seconds": 1796011501,
            "inventory": {
                "connection_uri": "qemu+unix:///session",
                "machines": [{
                    "id": "c9069cf9-16ac-4319-8c57-6b9f78d97a17",
                    "name": "alpinelinux3",
                    "active": false,
                    "persistent": true,
                    "trust": "BoxesCreated",
                    "disks": [{
                        "id": "vda",
                        "attachment": {
                            "source_type": "File",
                            "source": "/home/test/.local/share/gnome-boxes/images/alpinelinux3",
                            "device_type": "Disk",
                            "target_device": "vda",
                            "target_bus": "virtio",
                            "driver_format": "qcow2",
                            "read_only": false
                        },
                        "declared_candidate": true
                    }]
                }],
                "issues": []
            },
            "last_error": null
        }"#;

        let snapshot: WorkerSnapshot = serde_json::from_str(json).unwrap();
        assert_eq!(snapshot.api_version, EXPECTED_API_VERSION);
        let machine = &snapshot.inventory.unwrap().machines[0];
        assert_eq!(machine.name, "alpinelinux3");
        assert_eq!(
            machine.disks[0].attachment.driver_format.as_deref(),
            Some("qcow2")
        );
        assert!(machine.disks[0].declared_candidate);
    }
}
