//! Read-only recovery planning for durable interrupted jobs.
//!
//! The coordinator in this phase only evaluates evidence and emits a plan.
//! It never changes job state, opens or modifies disk images, inspects staging
//! artifacts, or authorizes execution. Those capabilities require later,
//! separately validated phases.

use serde::Serialize;

use super::job_store::JobRecord;
use super::jobs::JobState;
use super::machine_inventory::MachineInventory;
use super::recovery::{RecoveryAssessment, assess_recovery, collect_identity_evidence};

pub const RECOVERY_PLAN_API_VERSION: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RecoveryDisposition {
    InventoryUnavailable,
    ManualInterventionRequired,
    ArtifactInspectionRequired,
    EvidenceConsistentAwaitingCoordinator,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RecoveryPlanEntry {
    pub job_id: String,
    pub machine_id: String,
    pub disk_id: String,
    pub state: JobState,
    pub disposition: RecoveryDisposition,
    pub reasons: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RecoveryPlan {
    pub api_version: u32,
    pub entries: Vec<RecoveryPlanEntry>,
}

pub struct RecoveryCoordinator;

impl RecoveryCoordinator {
    /// Build a deterministic, read-only plan for interrupted/recovery-required
    /// jobs. Jobs in every other state are intentionally omitted.
    pub fn build(jobs: &[JobRecord], inventory: Option<&MachineInventory>) -> RecoveryPlan {
        let entries = jobs
            .iter()
            .filter(|job| {
                matches!(
                    job.state,
                    JobState::Interrupted | JobState::RecoveryRequired
                )
            })
            .map(|job| {
                let Some(inventory) = inventory else {
                    return RecoveryPlanEntry {
                        job_id: job.id.clone(),
                        machine_id: job.machine_id.clone(),
                        disk_id: job.disk_id.clone(),
                        state: job.state,
                        disposition: RecoveryDisposition::InventoryUnavailable,
                        reasons: vec![
                            "GNOME Boxes inventory is unavailable; identity checks cannot run"
                                .to_owned(),
                        ],
                    };
                };

                let evidence = collect_identity_evidence(
                    inventory,
                    &job.machine_id,
                    &job.disk_id,
                    &job.source_path,
                    &job.fingerprint,
                );

                let (disposition, reasons) = match assess_recovery(&evidence) {
                    RecoveryAssessment::ManualInterventionRequired { reasons } => (
                        RecoveryDisposition::ManualInterventionRequired,
                        reasons.into_iter().map(str::to_owned).collect(),
                    ),
                    RecoveryAssessment::ArtifactInspectionRequired { reasons } => (
                        RecoveryDisposition::ArtifactInspectionRequired,
                        reasons.into_iter().map(str::to_owned).collect(),
                    ),
                    RecoveryAssessment::EvidenceConsistentAwaitingCoordinator => (
                        RecoveryDisposition::EvidenceConsistentAwaitingCoordinator,
                        Vec::new(),
                    ),
                };

                RecoveryPlanEntry {
                    job_id: job.id.clone(),
                    machine_id: job.machine_id.clone(),
                    disk_id: job.disk_id.clone(),
                    state: job.state,
                    disposition,
                    reasons,
                }
            })
            .collect();

        RecoveryPlan {
            api_version: RECOVERY_PLAN_API_VERSION,
            entries,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn job(id: &str, state: JobState) -> JobRecord {
        JobRecord {
            id: id.to_owned(),
            machine_id: "machine-id".to_owned(),
            disk_id: "vda".to_owned(),
            source_path: "/nonexistent/disk.qcow2".to_owned(),
            fingerprint: "invalid-fingerprint".to_owned(),
            state,
            created_at_ms: 1,
            updated_at_ms: 2,
            error: None,
        }
    }

    #[test]
    fn plan_only_includes_jobs_that_require_reconciliation() {
        let jobs = vec![
            job("queued", JobState::Queued),
            job("interrupted", JobState::Interrupted),
            job("recovery", JobState::RecoveryRequired),
            job("completed", JobState::Completed),
        ];

        let plan = RecoveryCoordinator::build(&jobs, None);

        assert_eq!(plan.api_version, RECOVERY_PLAN_API_VERSION);
        assert_eq!(plan.entries.len(), 2);
        assert_eq!(plan.entries[0].job_id, "interrupted");
        assert_eq!(
            plan.entries[0].disposition,
            RecoveryDisposition::InventoryUnavailable
        );
        assert_eq!(plan.entries[1].job_id, "recovery");
    }

    #[test]
    fn available_inventory_fails_closed_for_missing_machine_and_source() {
        let jobs = vec![job("interrupted", JobState::Interrupted)];
        let inventory = MachineInventory {
            connection_uri: "qemu+unix:///session".to_owned(),
            machines: Vec::new(),
            issues: Vec::new(),
        };

        let plan = RecoveryCoordinator::build(&jobs, Some(&inventory));

        assert_eq!(plan.entries.len(), 1);
        assert_eq!(
            plan.entries[0].disposition,
            RecoveryDisposition::ManualInterventionRequired
        );
        assert!(!plan.entries[0].reasons.is_empty());
    }

    #[test]
    fn plan_is_read_only_and_does_not_mutate_job_records() {
        let jobs = vec![job("interrupted", JobState::Interrupted)];
        let original = jobs.clone();

        let _ = RecoveryCoordinator::build(&jobs, None);

        assert_eq!(jobs[0].state, original[0].state);
        assert_eq!(jobs[0].updated_at_ms, original[0].updated_at_ms);
    }
}
