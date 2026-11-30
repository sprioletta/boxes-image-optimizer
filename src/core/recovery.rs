//! Conservative, read-only recovery assessment policy.
//!
//! This module never touches disk images and never changes job state. It
//! evaluates evidence collected by future worker-owned inspectors. A positive
//! result is deliberately not an authorization to resume, install, recover or
//! roll back an image.

use serde::{Deserialize, Serialize};
use std::os::unix::fs::MetadataExt;
use std::path::Path;

/// Stable filesystem identity captured without opening or modifying the image.
///
/// The serialized representation can be stored in a job's fingerprint field.
/// It intentionally includes inode and device identity, not just file size or
/// timestamps. A file with multiple hard links is rejected.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceFileIdentity {
    pub device: u64,
    pub inode: u64,
    pub link_count: u64,
    pub size: u64,
    pub modified_seconds: i64,
    pub modified_nanoseconds: i64,
    pub changed_seconds: i64,
    pub changed_nanoseconds: i64,
}

impl SourceFileIdentity {
    /// Inspect metadata only. symlink_metadata does not follow a final symlink;
    /// no file contents are read and no filesystem state is changed.
    pub fn inspect(path: &Path) -> Result<Self, String> {
        let metadata = std::fs::symlink_metadata(path)
            .map_err(|error| format!("cannot inspect source file metadata: {error}"))?;

        if metadata.file_type().is_symlink() {
            return Err("source path is a symbolic link".to_owned());
        }
        if !metadata.file_type().is_file() {
            return Err("source path is not a regular file".to_owned());
        }
        if metadata.nlink() != 1 {
            return Err(format!(
                "source file has {} hard links; exactly one is required",
                metadata.nlink()
            ));
        }

        Ok(Self {
            device: metadata.dev(),
            inode: metadata.ino(),
            link_count: metadata.nlink(),
            size: metadata.len(),
            modified_seconds: metadata.mtime(),
            modified_nanoseconds: metadata.mtime_nsec(),
            changed_seconds: metadata.ctime(),
            changed_nanoseconds: metadata.ctime_nsec(),
        })
    }

    /// Encode the identity for durable storage in a job record.
    pub fn to_fingerprint(&self) -> Result<String, String> {
        serde_json::to_string(self)
            .map_err(|error| format!("cannot serialize source file identity: {error}"))
    }

    /// Compare current metadata with a previously stored identity.
    /// Invalid or legacy fingerprints are errors and must fail closed.
    pub fn matches_fingerprint(path: &Path, fingerprint: &str) -> Result<bool, String> {
        let expected: Self = serde_json::from_str(fingerprint)
            .map_err(|error| format!("stored source fingerprint is invalid: {error}"))?;
        Ok(Self::inspect(path)? == expected)
    }
}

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

    fn temporary_path(label: &str) -> std::path::PathBuf {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!(
            "boxes-recovery-{label}-{}-{stamp}",
            std::process::id()
        ))
    }

    #[test]
    fn source_identity_fingerprint_matches_unchanged_regular_file() {
        let path = temporary_path("identity");
        std::fs::write(&path, b"metadata-only inspection test").unwrap();

        let identity = SourceFileIdentity::inspect(&path).unwrap();
        let fingerprint = identity.to_fingerprint().unwrap();
        assert!(SourceFileIdentity::matches_fingerprint(&path, &fingerprint).unwrap());

        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn source_identity_detects_replaced_file_even_with_same_size() {
        let path = temporary_path("replacement");
        std::fs::write(&path, b"original").unwrap();
        let fingerprint = SourceFileIdentity::inspect(&path)
            .unwrap()
            .to_fingerprint()
            .unwrap();

        std::fs::remove_file(&path).unwrap();
        std::fs::write(&path, b"replaced").unwrap();

        assert!(!SourceFileIdentity::matches_fingerprint(&path, &fingerprint).unwrap());
        std::fs::remove_file(path).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn source_identity_rejects_symbolic_links() {
        use std::os::unix::fs::symlink;

        let target = temporary_path("symlink-target");
        let link = temporary_path("symlink");
        std::fs::write(&target, b"target").unwrap();
        symlink(&target, &link).unwrap();

        assert!(SourceFileIdentity::inspect(&link).is_err());

        std::fs::remove_file(link).unwrap();
        std::fs::remove_file(target).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn source_identity_rejects_hard_linked_files() {
        let original = temporary_path("hardlink-original");
        let alias = temporary_path("hardlink-alias");
        std::fs::write(&original, b"shared inode").unwrap();
        std::fs::hard_link(&original, &alias).unwrap();

        assert!(SourceFileIdentity::inspect(&original).is_err());
        assert!(SourceFileIdentity::inspect(&alias).is_err());

        std::fs::remove_file(alias).unwrap();
        std::fs::remove_file(original).unwrap();
    }

    #[test]
    fn source_identity_rejects_directories_and_invalid_fingerprints() {
        let directory = temporary_path("directory");
        std::fs::create_dir(&directory).unwrap();
        assert!(SourceFileIdentity::inspect(&directory).is_err());
        assert!(SourceFileIdentity::matches_fingerprint(&directory, "legacy-fingerprint").is_err());
        std::fs::remove_dir(directory).unwrap();
    }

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
