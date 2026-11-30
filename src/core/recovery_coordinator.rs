//! Read-only recovery planning for durable interrupted jobs.
//!
//! The coordinator evaluates machine identity and the latest durable artifact
//! inspection. Metadata inspection is never treated as content integrity or
//! authorization. This module does not mutate jobs or filesystem artifacts.

use std::collections::{HashMap, HashSet};

use serde::Serialize;

use super::artifact_inspection::{
    ARTIFACT_INSPECTION_API_VERSION, ArtifactInspectionReport, ArtifactKind, ArtifactStatus,
};
use super::job_store::{ArtifactInspectionReportRecord, ArtifactRecord, JobRecord};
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ArtifactInspectionState {
    NotInspected,
    ManifestEmpty,
    MetadataOnly,
    ChangedSinceInspection,
    IncompleteOrStale,
    ContainsUnsafeArtifacts,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ArtifactInspectionSummary {
    pub state: ArtifactInspectionState,
    pub manifest_artifact_count: usize,
    pub inspected_artifact_count: usize,
    pub inspected_at_ms: Option<i64>,
    pub reasons: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RecoveryPlanEntry {
    pub job_id: String,
    pub machine_id: String,
    pub disk_id: String,
    pub state: JobState,
    pub disposition: RecoveryDisposition,
    pub reasons: Vec<String>,
    pub artifact_inspection: ArtifactInspectionSummary,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RecoveryPlan {
    pub api_version: u32,
    pub entries: Vec<RecoveryPlanEntry>,
}

pub struct RecoveryCoordinator;

impl RecoveryCoordinator {
    /// Build a deterministic, read-only plan. Only the latest report is
    /// considered, and it must describe the current manifest exactly.
    pub fn build(
        jobs: &[JobRecord],
        inventory: Option<&MachineInventory>,
        manifests: &HashMap<String, Vec<ArtifactRecord>>,
        reports: &HashMap<String, ArtifactInspectionReportRecord>,
    ) -> RecoveryPlan {
        Self::build_with_live_inspections(jobs, inventory, manifests, reports, &HashMap::new())
    }

    /// Build a read-only plan and compare durable evidence with a fresh,
    /// metadata-only observation of the same manifest paths.
    pub fn build_with_live_inspections(
        jobs: &[JobRecord],
        inventory: Option<&MachineInventory>,
        manifests: &HashMap<String, Vec<ArtifactRecord>>,
        reports: &HashMap<String, ArtifactInspectionReportRecord>,
        live_inspections: &HashMap<String, ArtifactInspectionReport>,
    ) -> RecoveryPlan {
        let entries = jobs
            .iter()
            .filter(|job| {
                matches!(
                    job.state,
                    JobState::Interrupted | JobState::RecoveryRequired
                )
            })
            .map(|job| {
                let manifest = manifests.get(&job.id).map(Vec::as_slice).unwrap_or(&[]);
                let artifact_inspection = assess_artifact_inspection(
                    &job.id,
                    manifest,
                    reports.get(&job.id),
                    live_inspections.get(&job.id),
                );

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
                        artifact_inspection,
                    };
                };

                let evidence = collect_identity_evidence(
                    inventory,
                    &job.machine_id,
                    &job.disk_id,
                    &job.source_path,
                    &job.fingerprint,
                );

                let (disposition, reasons) = apply_artifact_inspection_gate(
                    assess_recovery(&evidence),
                    &artifact_inspection,
                );

                RecoveryPlanEntry {
                    job_id: job.id.clone(),
                    machine_id: job.machine_id.clone(),
                    disk_id: job.disk_id.clone(),
                    state: job.state,
                    disposition,
                    reasons,
                    artifact_inspection,
                }
            })
            .collect();

        RecoveryPlan {
            api_version: RECOVERY_PLAN_API_VERSION,
            entries,
        }
    }
}

/// Combine identity evidence with the independent artifact-inspection result.
/// A durable metadata report is never sufficient by itself: only a complete,
/// current metadata report can pass this gate, and content-integrity checks
/// remain the responsibility of the recovery evidence policy.
fn apply_artifact_inspection_gate(
    assessment: RecoveryAssessment,
    artifact_inspection: &ArtifactInspectionSummary,
) -> (RecoveryDisposition, Vec<String>) {
    let mut assessment_reasons = match &assessment {
        RecoveryAssessment::ManualInterventionRequired { reasons }
        | RecoveryAssessment::ArtifactInspectionRequired { reasons } => {
            reasons.iter().map(|reason| (*reason).to_owned()).collect()
        }
        RecoveryAssessment::EvidenceConsistentAwaitingCoordinator => Vec::new(),
    };

    // Identity failures always retain the strongest blocking disposition.
    if matches!(
        &assessment,
        RecoveryAssessment::ManualInterventionRequired { .. }
    ) {
        if artifact_inspection.state != ArtifactInspectionState::MetadataOnly {
            assessment_reasons.extend(artifact_inspection.reasons.iter().cloned());
        }
        return (
            RecoveryDisposition::ManualInterventionRequired,
            assessment_reasons,
        );
    }

    if artifact_inspection.state == ArtifactInspectionState::ContainsUnsafeArtifacts {
        assessment_reasons.extend(artifact_inspection.reasons.iter().cloned());
        return (
            RecoveryDisposition::ManualInterventionRequired,
            assessment_reasons,
        );
    }

    if artifact_inspection.state != ArtifactInspectionState::MetadataOnly {
        assessment_reasons.extend(artifact_inspection.reasons.iter().cloned());
        return (
            RecoveryDisposition::ArtifactInspectionRequired,
            assessment_reasons,
        );
    }

    match assessment {
        RecoveryAssessment::ManualInterventionRequired { .. } => unreachable!(),
        RecoveryAssessment::ArtifactInspectionRequired { .. } => {
            assessment_reasons.extend(artifact_inspection.reasons.iter().cloned());
            (
                RecoveryDisposition::ArtifactInspectionRequired,
                assessment_reasons,
            )
        }
        RecoveryAssessment::EvidenceConsistentAwaitingCoordinator => (
            RecoveryDisposition::EvidenceConsistentAwaitingCoordinator,
            Vec::new(),
        ),
    }
}

fn assess_artifact_inspection(
    job_id: &str,
    manifest: &[ArtifactRecord],
    latest_report: Option<&ArtifactInspectionReportRecord>,
    live_inspection: Option<&ArtifactInspectionReport>,
) -> ArtifactInspectionSummary {
    let Some(record) = latest_report else {
        return ArtifactInspectionSummary {
            state: ArtifactInspectionState::NotInspected,
            manifest_artifact_count: manifest.len(),
            inspected_artifact_count: 0,
            inspected_at_ms: None,
            reasons: vec!["no durable artifact inspection report exists for this job".to_owned()],
        };
    };

    let report: ArtifactInspectionReport = match serde_json::from_value(record.report.clone()) {
        Ok(report) => report,
        Err(error) => {
            return ArtifactInspectionSummary {
                state: ArtifactInspectionState::IncompleteOrStale,
                manifest_artifact_count: manifest.len(),
                inspected_artifact_count: 0,
                inspected_at_ms: Some(record.inspected_at_ms),
                reasons: vec![format!(
                    "latest artifact inspection report is invalid: {error}"
                )],
            };
        }
    };

    if record.job_id != job_id
        || report.job_id != job_id
        || report.api_version != ARTIFACT_INSPECTION_API_VERSION
    {
        return ArtifactInspectionSummary {
            state: ArtifactInspectionState::IncompleteOrStale,
            manifest_artifact_count: manifest.len(),
            inspected_artifact_count: report.entries.len(),
            inspected_at_ms: Some(record.inspected_at_ms),
            reasons: vec![
                "latest artifact inspection report has a mismatched job ID or unsupported API version"
                    .to_owned(),
            ],
        };
    }

    if let Some(live) = live_inspection {
        if live.api_version != ARTIFACT_INSPECTION_API_VERSION || live.job_id != job_id {
            return ArtifactInspectionSummary {
                state: ArtifactInspectionState::IncompleteOrStale,
                manifest_artifact_count: manifest.len(),
                inspected_artifact_count: report.entries.len(),
                inspected_at_ms: Some(record.inspected_at_ms),
                reasons: vec![
                    "fresh metadata inspection has a mismatched job ID or unsupported API version"
                        .to_owned(),
                ],
            };
        }
        if live.entries != report.entries {
            return ArtifactInspectionSummary {
                state: ArtifactInspectionState::ChangedSinceInspection,
                manifest_artifact_count: manifest.len(),
                inspected_artifact_count: report.entries.len(),
                inspected_at_ms: Some(record.inspected_at_ms),
                reasons: vec![
                    "artifact metadata differs from the latest durable inspection; the artifact may have changed or been replaced"
                        .to_owned(),
                ],
            };
        }
    }

    let manifest_by_id: HashMap<_, _> = manifest
        .iter()
        .map(|artifact| (artifact.id.as_str(), artifact))
        .collect();
    if manifest_by_id.len() != manifest.len()
        || manifest.iter().any(|artifact| artifact.job_id != job_id)
        || report.entries.len() != manifest.len()
    {
        return ArtifactInspectionSummary {
            state: ArtifactInspectionState::IncompleteOrStale,
            manifest_artifact_count: manifest.len(),
            inspected_artifact_count: report.entries.len(),
            inspected_at_ms: Some(record.inspected_at_ms),
            reasons: vec![
                "latest inspection does not contain exactly one entry for every current, job-scoped manifest artifact"
                    .to_owned(),
            ],
        };
    }

    let mut inspected_ids = HashSet::with_capacity(report.entries.len());
    let mut unsafe_reasons = Vec::new();
    for entry in &report.entries {
        if !inspected_ids.insert(entry.artifact_id.as_str()) {
            return ArtifactInspectionSummary {
                state: ArtifactInspectionState::IncompleteOrStale,
                manifest_artifact_count: manifest.len(),
                inspected_artifact_count: report.entries.len(),
                inspected_at_ms: Some(record.inspected_at_ms),
                reasons: vec![format!(
                    "latest inspection contains duplicate entries for artifact ID {}",
                    entry.artifact_id
                )],
            };
        }

        let Some(artifact) = manifest_by_id.get(entry.artifact_id.as_str()) else {
            return ArtifactInspectionSummary {
                state: ArtifactInspectionState::IncompleteOrStale,
                manifest_artifact_count: manifest.len(),
                inspected_artifact_count: report.entries.len(),
                inspected_at_ms: Some(record.inspected_at_ms),
                reasons: vec![format!(
                    "inspection contains artifact ID {} that is not in the current manifest",
                    entry.artifact_id
                )],
            };
        };

        if record.inspected_at_ms < artifact.recorded_at_ms {
            return ArtifactInspectionSummary {
                state: ArtifactInspectionState::IncompleteOrStale,
                manifest_artifact_count: manifest.len(),
                inspected_artifact_count: report.entries.len(),
                inspected_at_ms: Some(record.inspected_at_ms),
                reasons: vec![format!(
                    "inspection for artifact {} predates its manifest registration",
                    entry.artifact_id
                )],
            };
        }

        if entry.inspection.path != std::path::Path::new(&artifact.path)
            || entry.inspection.kind != artifact.kind
        {
            return ArtifactInspectionSummary {
                state: ArtifactInspectionState::IncompleteOrStale,
                manifest_artifact_count: manifest.len(),
                inspected_artifact_count: report.entries.len(),
                inspected_at_ms: Some(record.inspected_at_ms),
                reasons: vec![format!(
                    "inspection metadata for artifact {} no longer matches the current manifest",
                    entry.artifact_id
                )],
            };
        }

        if entry.inspection.api_version != ARTIFACT_INSPECTION_API_VERSION {
            return ArtifactInspectionSummary {
                state: ArtifactInspectionState::IncompleteOrStale,
                manifest_artifact_count: manifest.len(),
                inspected_artifact_count: report.entries.len(),
                inspected_at_ms: Some(record.inspected_at_ms),
                reasons: vec![format!(
                    "inspection for artifact {} uses an unsupported API version",
                    entry.artifact_id
                )],
            };
        }

        let expected_status = match artifact.kind {
            ArtifactKind::TemporaryDirectory => ArtifactStatus::VerifiedDirectoryMetadata,
            ArtifactKind::Backup | ArtifactKind::StagingImage | ArtifactKind::RollbackImage => {
                ArtifactStatus::VerifiedRegularFileMetadata
            }
        };
        if entry.inspection.status != expected_status {
            unsafe_reasons.push(format!(
                "artifact {} has inspection status {:?}",
                artifact.id, entry.inspection.status
            ));
        }
    }

    if !unsafe_reasons.is_empty() {
        return ArtifactInspectionSummary {
            state: ArtifactInspectionState::ContainsUnsafeArtifacts,
            manifest_artifact_count: manifest.len(),
            inspected_artifact_count: report.entries.len(),
            inspected_at_ms: Some(record.inspected_at_ms),
            reasons: unsafe_reasons,
        };
    }

    if manifest.is_empty() {
        ArtifactInspectionSummary {
            state: ArtifactInspectionState::ManifestEmpty,
            manifest_artifact_count: 0,
            inspected_artifact_count: 0,
            inspected_at_ms: Some(record.inspected_at_ms),
            reasons: vec![
                "the manifest was inspected and contains no registered recovery artifacts"
                    .to_owned(),
            ],
        }
    } else {
        ArtifactInspectionSummary {
            state: ArtifactInspectionState::MetadataOnly,
            manifest_artifact_count: manifest.len(),
            inspected_artifact_count: report.entries.len(),
            inspected_at_ms: Some(record.inspected_at_ms),
            reasons: vec![
                "artifact metadata matches the current manifest; file contents and integrity have not been verified"
                    .to_owned(),
            ],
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

    fn empty_report(job_id: &str, id: &str) -> ArtifactInspectionReportRecord {
        ArtifactInspectionReportRecord {
            id: id.to_owned(),
            job_id: job_id.to_owned(),
            inspected_at_ms: 123,
            report: serde_json::json!({
                "api_version": ARTIFACT_INSPECTION_API_VERSION,
                "job_id": job_id,
                "entries": []
            }),
        }
    }

    fn artifact_summary(state: ArtifactInspectionState) -> ArtifactInspectionSummary {
        ArtifactInspectionSummary {
            state,
            manifest_artifact_count: 1,
            inspected_artifact_count: 1,
            inspected_at_ms: Some(123),
            reasons: vec!["artifact inspection is not sufficient".to_owned()],
        }
    }

    #[test]
    fn missing_or_empty_artifact_inspection_blocks_consistent_identity_evidence() {
        for state in [
            ArtifactInspectionState::NotInspected,
            ArtifactInspectionState::ManifestEmpty,
            ArtifactInspectionState::ChangedSinceInspection,
            ArtifactInspectionState::IncompleteOrStale,
        ] {
            let (disposition, reasons) = apply_artifact_inspection_gate(
                RecoveryAssessment::EvidenceConsistentAwaitingCoordinator,
                &artifact_summary(state),
            );
            assert_eq!(disposition, RecoveryDisposition::ArtifactInspectionRequired);
            assert!(!reasons.is_empty());
        }
    }

    #[test]
    fn unsafe_artifacts_require_manual_intervention_even_with_consistent_identity() {
        let (disposition, reasons) = apply_artifact_inspection_gate(
            RecoveryAssessment::EvidenceConsistentAwaitingCoordinator,
            &artifact_summary(ArtifactInspectionState::ContainsUnsafeArtifacts),
        );

        assert_eq!(disposition, RecoveryDisposition::ManualInterventionRequired);
        assert!(!reasons.is_empty());
    }

    #[test]
    fn artifact_inspection_never_downgrades_identity_failures() {
        for state in [
            ArtifactInspectionState::NotInspected,
            ArtifactInspectionState::ManifestEmpty,
            ArtifactInspectionState::MetadataOnly,
            ArtifactInspectionState::ChangedSinceInspection,
            ArtifactInspectionState::IncompleteOrStale,
            ArtifactInspectionState::ContainsUnsafeArtifacts,
        ] {
            let (disposition, reasons) = apply_artifact_inspection_gate(
                RecoveryAssessment::ManualInterventionRequired {
                    reasons: vec!["source identity is not confirmed"],
                },
                &artifact_summary(state),
            );

            assert_eq!(disposition, RecoveryDisposition::ManualInterventionRequired);
            assert!(
                reasons
                    .iter()
                    .any(|reason| reason.contains("source identity"))
            );
        }
    }

    #[test]
    fn metadata_only_artifact_inspection_does_not_claim_content_integrity() {
        let (disposition, reasons) = apply_artifact_inspection_gate(
            RecoveryAssessment::ArtifactInspectionRequired {
                reasons: vec!["backup content integrity is not verified"],
            },
            &artifact_summary(ArtifactInspectionState::MetadataOnly),
        );

        assert_eq!(disposition, RecoveryDisposition::ArtifactInspectionRequired);
        assert!(
            reasons
                .iter()
                .any(|reason| reason.contains("content integrity"))
        );
    }

    #[test]
    fn complete_metadata_and_identity_evidence_only_reaches_coordinator_gate() {
        let (disposition, reasons) = apply_artifact_inspection_gate(
            RecoveryAssessment::EvidenceConsistentAwaitingCoordinator,
            &artifact_summary(ArtifactInspectionState::MetadataOnly),
        );

        assert_eq!(
            disposition,
            RecoveryDisposition::EvidenceConsistentAwaitingCoordinator
        );
        assert!(reasons.is_empty());
    }

    #[test]
    fn plan_only_includes_jobs_that_require_reconciliation() {
        let jobs = vec![
            job("queued", JobState::Queued),
            job("interrupted", JobState::Interrupted),
            job("recovery", JobState::RecoveryRequired),
            job("completed", JobState::Completed),
        ];

        let plan = RecoveryCoordinator::build(&jobs, None, &HashMap::new(), &HashMap::new());

        assert_eq!(plan.api_version, RECOVERY_PLAN_API_VERSION);
        assert_eq!(plan.entries.len(), 2);
        assert_eq!(plan.entries[0].job_id, "interrupted");
        assert_eq!(
            plan.entries[0].disposition,
            RecoveryDisposition::InventoryUnavailable
        );
        assert_eq!(
            plan.entries[0].artifact_inspection.state,
            ArtifactInspectionState::NotInspected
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

        let plan =
            RecoveryCoordinator::build(&jobs, Some(&inventory), &HashMap::new(), &HashMap::new());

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

        let _ = RecoveryCoordinator::build(&jobs, None, &HashMap::new(), &HashMap::new());

        assert_eq!(jobs[0].state, original[0].state);
        assert_eq!(jobs[0].updated_at_ms, original[0].updated_at_ms);
    }

    #[test]
    fn latest_empty_manifest_report_is_distinguished_from_no_report() {
        let jobs = vec![job("interrupted", JobState::Interrupted)];
        let mut reports = HashMap::new();
        reports.insert(
            "interrupted".to_owned(),
            empty_report("interrupted", "report-1"),
        );

        let plan = RecoveryCoordinator::build(&jobs, None, &HashMap::new(), &reports);

        assert_eq!(
            plan.entries[0].artifact_inspection.state,
            ArtifactInspectionState::ManifestEmpty
        );
        assert_eq!(
            plan.entries[0].artifact_inspection.inspected_at_ms,
            Some(123)
        );
    }

    #[test]
    fn report_for_old_manifest_is_not_treated_as_current_inspection() {
        let jobs = vec![job("interrupted", JobState::Interrupted)];
        let artifact = ArtifactRecord {
            id: "artifact-current".to_owned(),
            job_id: "interrupted".to_owned(),
            kind: ArtifactKind::Backup,
            path: "/tmp/current-backup.qcow2".to_owned(),
            recorded_at_ms: 1,
        };
        let mut manifests = HashMap::new();
        manifests.insert("interrupted".to_owned(), vec![artifact]);
        let mut reports = HashMap::new();
        reports.insert(
            "interrupted".to_owned(),
            empty_report("interrupted", "report-old"),
        );

        let plan = RecoveryCoordinator::build(&jobs, None, &manifests, &reports);

        assert_eq!(
            plan.entries[0].artifact_inspection.state,
            ArtifactInspectionState::IncompleteOrStale
        );
    }

    #[test]
    fn metadata_only_report_never_claims_content_integrity() {
        let jobs = vec![job("interrupted", JobState::Interrupted)];
        let artifact = ArtifactRecord {
            id: "artifact-backup".to_owned(),
            job_id: "interrupted".to_owned(),
            kind: ArtifactKind::Backup,
            path: "/tmp/backup.qcow2".to_owned(),
            recorded_at_ms: 1,
        };
        let inspection = serde_json::json!({
            "api_version": ARTIFACT_INSPECTION_API_VERSION,
            "path": "/tmp/backup.qcow2",
            "kind": "backup",
            "status": "verified_regular_file_metadata",
            "device": 1,
            "inode": 2,
            "link_count": 1,
            "size_bytes": 42,
            "modified_seconds": 1,
            "modified_nanoseconds": 0,
            "changed_seconds": 1,
            "changed_nanoseconds": 0,
            "reason": null
        });
        let report = ArtifactInspectionReportRecord {
            id: "report-current".to_owned(),
            job_id: "interrupted".to_owned(),
            inspected_at_ms: 456,
            report: serde_json::json!({
                "api_version": ARTIFACT_INSPECTION_API_VERSION,
                "job_id": "interrupted",
                "entries": [{
                    "artifact_id": "artifact-backup",
                    "inspection": inspection
                }]
            }),
        };
        let mut manifests = HashMap::new();
        manifests.insert("interrupted".to_owned(), vec![artifact]);
        let mut reports = HashMap::new();
        reports.insert("interrupted".to_owned(), report);

        let plan = RecoveryCoordinator::build(&jobs, None, &manifests, &reports);

        assert_eq!(
            plan.entries[0].artifact_inspection.state,
            ArtifactInspectionState::MetadataOnly
        );
        assert!(
            plan.entries[0].artifact_inspection.reasons[0]
                .contains("integrity have not been verified")
        );
        assert_ne!(
            plan.entries[0].disposition,
            RecoveryDisposition::EvidenceConsistentAwaitingCoordinator
        );
    }

    fn single_artifact_report(
        job_id: &str,
        artifact_id: &str,
        size: u64,
        inode: u64,
    ) -> ArtifactInspectionReport {
        serde_json::from_value(serde_json::json!({
            "api_version": ARTIFACT_INSPECTION_API_VERSION,
            "job_id": job_id,
            "entries": [{
                "artifact_id": artifact_id,
                "inspection": {
                    "api_version": ARTIFACT_INSPECTION_API_VERSION,
                    "path": "/tmp/live-backup.qcow2",
                    "kind": "backup",
                    "status": "verified_regular_file_metadata",
                    "device": 1,
                    "inode": inode,
                    "link_count": 1,
                    "size_bytes": size,
                    "modified_seconds": 10,
                    "modified_nanoseconds": 0,
                    "changed_seconds": 10,
                    "changed_nanoseconds": 0,
                    "reason": null
                }
            }]
        }))
        .unwrap()
    }

    #[test]
    fn live_metadata_change_invalidates_a_durable_inspection() {
        let jobs = vec![job("interrupted", JobState::Interrupted)];
        let artifact = ArtifactRecord {
            id: "artifact-live".to_owned(),
            job_id: "interrupted".to_owned(),
            kind: ArtifactKind::Backup,
            path: "/tmp/live-backup.qcow2".to_owned(),
            recorded_at_ms: 1,
        };
        let durable = single_artifact_report("interrupted", "artifact-live", 42, 100);
        let mut manifests = HashMap::new();
        manifests.insert("interrupted".to_owned(), vec![artifact]);
        let mut reports = HashMap::new();
        reports.insert(
            "interrupted".to_owned(),
            ArtifactInspectionReportRecord {
                id: "durable-report".to_owned(),
                job_id: "interrupted".to_owned(),
                inspected_at_ms: 456,
                report: serde_json::to_value(&durable).unwrap(),
            },
        );
        let mut live = HashMap::new();
        live.insert(
            "interrupted".to_owned(),
            single_artifact_report("interrupted", "artifact-live", 43, 101),
        );

        let plan = RecoveryCoordinator::build_with_live_inspections(
            &jobs, None, &manifests, &reports, &live,
        );

        assert_eq!(
            plan.entries[0].artifact_inspection.state,
            ArtifactInspectionState::ChangedSinceInspection
        );
        assert!(plan.entries[0].artifact_inspection.reasons[0].contains("differs"));
    }

    #[test]
    fn unchanged_live_metadata_preserves_metadata_only_assessment() {
        let jobs = vec![job("interrupted", JobState::Interrupted)];
        let artifact = ArtifactRecord {
            id: "artifact-live".to_owned(),
            job_id: "interrupted".to_owned(),
            kind: ArtifactKind::Backup,
            path: "/tmp/live-backup.qcow2".to_owned(),
            recorded_at_ms: 1,
        };
        let durable = single_artifact_report("interrupted", "artifact-live", 42, 100);
        let mut manifests = HashMap::new();
        manifests.insert("interrupted".to_owned(), vec![artifact]);
        let mut reports = HashMap::new();
        reports.insert(
            "interrupted".to_owned(),
            ArtifactInspectionReportRecord {
                id: "durable-report".to_owned(),
                job_id: "interrupted".to_owned(),
                inspected_at_ms: 456,
                report: serde_json::to_value(&durable).unwrap(),
            },
        );
        let mut live = HashMap::new();
        live.insert(
            "interrupted".to_owned(),
            single_artifact_report("interrupted", "artifact-live", 42, 100),
        );

        let plan = RecoveryCoordinator::build_with_live_inspections(
            &jobs, None, &manifests, &reports, &live,
        );

        assert_eq!(
            plan.entries[0].artifact_inspection.state,
            ArtifactInspectionState::MetadataOnly
        );
    }

    #[test]
    fn duplicate_report_entries_cannot_cover_a_manifest() {
        let jobs = vec![job("interrupted", JobState::Interrupted)];
        let artifacts = vec![
            ArtifactRecord {
                id: "artifact-one".to_owned(),
                job_id: "interrupted".to_owned(),
                kind: ArtifactKind::Backup,
                path: "/tmp/one.qcow2".to_owned(),
                recorded_at_ms: 1,
            },
            ArtifactRecord {
                id: "artifact-two".to_owned(),
                job_id: "interrupted".to_owned(),
                kind: ArtifactKind::Backup,
                path: "/tmp/two.qcow2".to_owned(),
                recorded_at_ms: 1,
            },
        ];
        let inspection = serde_json::json!({
            "api_version": ARTIFACT_INSPECTION_API_VERSION,
            "path": "/tmp/one.qcow2",
            "kind": "backup",
            "status": "verified_regular_file_metadata",
            "device": 1,
            "inode": 2,
            "link_count": 1,
            "size_bytes": 42,
            "modified_seconds": 1,
            "modified_nanoseconds": 0,
            "changed_seconds": 1,
            "changed_nanoseconds": 0,
            "reason": null
        });
        let report = ArtifactInspectionReportRecord {
            id: "report-duplicate".to_owned(),
            job_id: "interrupted".to_owned(),
            inspected_at_ms: 456,
            report: serde_json::json!({
                "api_version": ARTIFACT_INSPECTION_API_VERSION,
                "job_id": "interrupted",
                "entries": [
                    {"artifact_id": "artifact-one", "inspection": inspection.clone()},
                    {"artifact_id": "artifact-one", "inspection": inspection}
                ]
            }),
        };
        let mut manifests = HashMap::new();
        manifests.insert("interrupted".to_owned(), artifacts);
        let mut reports = HashMap::new();
        reports.insert("interrupted".to_owned(), report);

        let plan = RecoveryCoordinator::build(&jobs, None, &manifests, &reports);

        assert_eq!(
            plan.entries[0].artifact_inspection.state,
            ArtifactInspectionState::IncompleteOrStale
        );
        assert!(plan.entries[0].artifact_inspection.reasons[0].contains("duplicate"));
    }

    #[test]
    fn report_created_before_manifest_registration_is_stale() {
        let jobs = vec![job("interrupted", JobState::Interrupted)];
        let artifact = ArtifactRecord {
            id: "artifact-late".to_owned(),
            job_id: "interrupted".to_owned(),
            kind: ArtifactKind::Backup,
            path: "/tmp/late-backup.qcow2".to_owned(),
            recorded_at_ms: 500,
        };
        let inspection = serde_json::json!({
            "api_version": ARTIFACT_INSPECTION_API_VERSION,
            "path": "/tmp/late-backup.qcow2",
            "kind": "backup",
            "status": "verified_regular_file_metadata",
            "device": 1,
            "inode": 2,
            "link_count": 1,
            "size_bytes": 42,
            "modified_seconds": 1,
            "modified_nanoseconds": 0,
            "changed_seconds": 1,
            "changed_nanoseconds": 0,
            "reason": null
        });
        let report = ArtifactInspectionReportRecord {
            id: "report-before-registration".to_owned(),
            job_id: "interrupted".to_owned(),
            inspected_at_ms: 456,
            report: serde_json::json!({
                "api_version": ARTIFACT_INSPECTION_API_VERSION,
                "job_id": "interrupted",
                "entries": [{
                    "artifact_id": "artifact-late",
                    "inspection": inspection
                }]
            }),
        };
        let mut manifests = HashMap::new();
        manifests.insert("interrupted".to_owned(), vec![artifact]);
        let mut reports = HashMap::new();
        reports.insert("interrupted".to_owned(), report);

        let plan = RecoveryCoordinator::build(&jobs, None, &manifests, &reports);

        assert_eq!(
            plan.entries[0].artifact_inspection.state,
            ArtifactInspectionState::IncompleteOrStale
        );
        assert!(plan.entries[0].artifact_inspection.reasons[0].contains("predates"));
    }

    #[test]
    fn foreign_job_manifest_entry_is_rejected_as_stale() {
        let jobs = vec![job("interrupted", JobState::Interrupted)];
        let artifact = ArtifactRecord {
            id: "foreign-artifact".to_owned(),
            job_id: "another-job".to_owned(),
            kind: ArtifactKind::Backup,
            path: "/tmp/foreign-backup.qcow2".to_owned(),
            recorded_at_ms: 1,
        };
        let inspection = serde_json::json!({
            "api_version": ARTIFACT_INSPECTION_API_VERSION,
            "path": "/tmp/foreign-backup.qcow2",
            "kind": "backup",
            "status": "verified_regular_file_metadata",
            "device": 1,
            "inode": 2,
            "link_count": 1,
            "size_bytes": 42,
            "modified_seconds": 1,
            "modified_nanoseconds": 0,
            "changed_seconds": 1,
            "changed_nanoseconds": 0,
            "reason": null
        });
        let report = ArtifactInspectionReportRecord {
            id: "report-foreign".to_owned(),
            job_id: "interrupted".to_owned(),
            inspected_at_ms: 456,
            report: serde_json::json!({
                "api_version": ARTIFACT_INSPECTION_API_VERSION,
                "job_id": "interrupted",
                "entries": [{
                    "artifact_id": "foreign-artifact",
                    "inspection": inspection
                }]
            }),
        };
        let mut manifests = HashMap::new();
        manifests.insert("interrupted".to_owned(), vec![artifact]);
        let mut reports = HashMap::new();
        reports.insert("interrupted".to_owned(), report);

        let plan = RecoveryCoordinator::build(&jobs, None, &manifests, &reports);

        assert_eq!(
            plan.entries[0].artifact_inspection.state,
            ArtifactInspectionState::IncompleteOrStale
        );
    }

    #[test]
    fn unsafe_artifact_status_is_reported_without_authorizing_recovery() {
        let jobs = vec![job("interrupted", JobState::Interrupted)];
        let artifact = ArtifactRecord {
            id: "artifact-missing".to_owned(),
            job_id: "interrupted".to_owned(),
            kind: ArtifactKind::Backup,
            path: "/tmp/missing-backup.qcow2".to_owned(),
            recorded_at_ms: 1,
        };
        let inspection = serde_json::json!({
            "api_version": ARTIFACT_INSPECTION_API_VERSION,
            "path": "/tmp/missing-backup.qcow2",
            "kind": "backup",
            "status": "missing",
            "device": null,
            "inode": null,
            "link_count": null,
            "size_bytes": null,
            "modified_seconds": null,
            "modified_nanoseconds": null,
            "changed_seconds": null,
            "changed_nanoseconds": null,
            "reason": "artifact path does not exist"
        });
        let report = ArtifactInspectionReportRecord {
            id: "report-missing".to_owned(),
            job_id: "interrupted".to_owned(),
            inspected_at_ms: 789,
            report: serde_json::json!({
                "api_version": ARTIFACT_INSPECTION_API_VERSION,
                "job_id": "interrupted",
                "entries": [{
                    "artifact_id": "artifact-missing",
                    "inspection": inspection
                }]
            }),
        };
        let mut manifests = HashMap::new();
        manifests.insert("interrupted".to_owned(), vec![artifact]);
        let mut reports = HashMap::new();
        reports.insert("interrupted".to_owned(), report);

        let plan = RecoveryCoordinator::build(&jobs, None, &manifests, &reports);

        assert_eq!(
            plan.entries[0].artifact_inspection.state,
            ArtifactInspectionState::ContainsUnsafeArtifacts
        );
        assert!(plan.entries[0].artifact_inspection.reasons[0].contains("missing"));
    }
}
