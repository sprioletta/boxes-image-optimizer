//! Conservative, read-only recovery assessment policy.
//!
//! This module never touches disk images and never changes job state. It
//! evaluates evidence collected by future worker-owned inspectors. A positive
//! result is deliberately not an authorization to resume, install, recover or
//! roll back an image.

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RecoveryEvidence {
    pub machine_uuid_matches: bool,
    pub machine_is_verified_boxes_domain: bool,
    pub machine_is_inactive: bool,
    pub machine_persistence_confirmed: bool,
    pub disk_target_matches: bool,
    pub disk_source_matches: bool,
    pub disk_is_declared_writable_qcow2: bool,
    pub source_is_regular_file: bool,
    pub source_is_not_symlink: bool,
    pub source_fingerprint_matches: bool,
    pub source_has_no_external_open_handles: bool,
    pub staging_artifacts_inspected: bool,
    pub backup_integrity_verified: bool,
    pub staging_integrity_verified: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RecoveryAssessment {
    /// One or more identity or safety checks failed or could not be confirmed.
    ManualInterventionRequired { reasons: Vec<&'static str> },
    /// Base identity checks passed, but recovery artifacts are not fully proven.
    ArtifactInspectionRequired { reasons: Vec<&'static str> },
    /// All requested evidence is consistent. A separate coordinator must still
    /// apply an explicit operation-specific policy before changing job state.
    EvidenceConsistentAwaitingCoordinator,
}

/// Assess recovery evidence without performing I/O or authorizing a mutation.
pub fn assess_recovery(evidence: &RecoveryEvidence) -> RecoveryAssessment {
    let identity_checks = [
        (
            evidence.machine_uuid_matches,
            "machine UUID does not match the job",
        ),
        (
            evidence.machine_is_verified_boxes_domain,
            "machine is not verified as a GNOME Boxes domain",
        ),
        (
            evidence.machine_is_inactive,
            "machine is active or its state is unknown",
        ),
        (
            evidence.machine_persistence_confirmed,
            "machine persistence is not confirmed",
        ),
        (
            evidence.disk_target_matches,
            "disk target does not match the job",
        ),
        (
            evidence.disk_source_matches,
            "declared disk source does not match the job",
        ),
        (
            evidence.disk_is_declared_writable_qcow2,
            "disk is not a declared writable QCOW2 candidate",
        ),
        (
            evidence.source_is_regular_file,
            "source is not a confirmed regular file",
        ),
        (
            evidence.source_is_not_symlink,
            "source path is a symlink or cannot be ruled out",
        ),
        (
            evidence.source_fingerprint_matches,
            "source file identity does not match the recorded fingerprint",
        ),
        (
            evidence.source_has_no_external_open_handles,
            "source file is open by another process or handle status is unknown",
        ),
    ];

    let identity_failures: Vec<_> = identity_checks
        .iter()
        .filter_map(|(passed, reason)| (!passed).then_some(*reason))
        .collect();
    if !identity_failures.is_empty() {
        return RecoveryAssessment::ManualInterventionRequired {
            reasons: identity_failures,
        };
    }

    let artifact_checks = [
        (
            evidence.staging_artifacts_inspected,
            "staging artifacts have not been completely inspected",
        ),
        (
            evidence.backup_integrity_verified,
            "backup integrity has not been verified",
        ),
        (
            evidence.staging_integrity_verified,
            "staging image integrity has not been verified",
        ),
    ];
    let artifact_gaps: Vec<_> = artifact_checks
        .iter()
        .filter_map(|(passed, reason)| (!passed).then_some(*reason))
        .collect();
    if !artifact_gaps.is_empty() {
        return RecoveryAssessment::ArtifactInspectionRequired {
            reasons: artifact_gaps,
        };
    }

    RecoveryAssessment::EvidenceConsistentAwaitingCoordinator
}

#[cfg(test)]
mod tests {
    use super::*;

    fn complete_evidence() -> RecoveryEvidence {
        RecoveryEvidence {
            machine_uuid_matches: true,
            machine_is_verified_boxes_domain: true,
            machine_is_inactive: true,
            machine_persistence_confirmed: true,
            disk_target_matches: true,
            disk_source_matches: true,
            disk_is_declared_writable_qcow2: true,
            source_is_regular_file: true,
            source_is_not_symlink: true,
            source_fingerprint_matches: true,
            source_has_no_external_open_handles: true,
            staging_artifacts_inspected: true,
            backup_integrity_verified: true,
            staging_integrity_verified: true,
        }
    }

    #[test]
    fn missing_machine_identity_fails_closed() {
        let mut evidence = complete_evidence();
        evidence.machine_uuid_matches = false;

        assert!(matches!(
            assess_recovery(&evidence),
            RecoveryAssessment::ManualInterventionRequired { .. }
        ));
    }

    #[test]
    fn unknown_or_active_machine_fails_closed() {
        let mut evidence = complete_evidence();
        evidence.machine_is_inactive = false;

        assert!(matches!(
            assess_recovery(&evidence),
            RecoveryAssessment::ManualInterventionRequired { .. }
        ));
    }

    #[test]
    fn source_fingerprint_mismatch_fails_closed() {
        let mut evidence = complete_evidence();
        evidence.source_fingerprint_matches = false;

        assert!(matches!(
            assess_recovery(&evidence),
            RecoveryAssessment::ManualInterventionRequired { .. }
        ));
    }

    #[test]
    fn verified_machine_and_source_still_require_artifact_inspection() {
        let mut evidence = complete_evidence();
        evidence.backup_integrity_verified = false;

        assert!(matches!(
            assess_recovery(&evidence),
            RecoveryAssessment::ArtifactInspectionRequired { .. }
        ));
    }

    #[test]
    fn complete_evidence_is_not_itself_recovery_authorization() {
        assert_eq!(
            assess_recovery(&complete_evidence()),
            RecoveryAssessment::EvidenceConsistentAwaitingCoordinator
        );
    }

    #[test]
    fn empty_evidence_fails_closed() {
        assert!(matches!(
            assess_recovery(&RecoveryEvidence::default()),
            RecoveryAssessment::ManualInterventionRequired { .. }
        ));
    }
}
