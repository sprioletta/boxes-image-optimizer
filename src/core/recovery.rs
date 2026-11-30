//! Conservative, read-only recovery assessment policy.
//!
//! This module never touches disk images and never changes job state. It
//! evaluates evidence collected by future worker-owned inspectors. A positive
//! result is deliberately not an authorization to resume, install, recover or
//! roll back an image.

use serde::{Deserialize, Serialize};
use std::fs::File;
use std::os::fd::AsRawFd;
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

/// RAII guard for the optimizer's advisory exclusive lock on a source inode.
/// This coordinates cooperating optimizer workers only; it does not stop
/// non-cooperating QEMU or other processes from opening or writing the image.
pub struct SourceFileLock {
    file: File,
    identity: SourceFileIdentity,
}

impl SourceFileLock {
    /// Acquire a non-blocking exclusive advisory lock and verify the opened
    /// descriptor still identifies the exact previously inspected file.
    pub fn acquire(path: &Path, expected: &SourceFileIdentity) -> Result<Self, String> {
        use std::os::unix::fs::OpenOptionsExt;

        let file = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_CLOEXEC | libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(path)
            .map_err(|error| format!("cannot open source for exclusive coordination: {error}"))?;

        let result = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
        if result != 0 {
            return Err(format!(
                "cannot acquire source exclusive lock: {}",
                std::io::Error::last_os_error()
            ));
        }

        let metadata = file
            .metadata()
            .map_err(|error| format!("cannot inspect locked source descriptor: {error}"))?;
        if !metadata.file_type().is_file() || metadata.nlink() != 1 {
            return Err("locked source is not a single-link regular file".to_owned());
        }

        let locked_identity = SourceFileIdentity {
            device: metadata.dev(),
            inode: metadata.ino(),
            link_count: metadata.nlink(),
            size: metadata.len(),
            modified_seconds: metadata.mtime(),
            modified_nanoseconds: metadata.mtime_nsec(),
            changed_seconds: metadata.ctime(),
            changed_nanoseconds: metadata.ctime_nsec(),
        };
        if &locked_identity != expected {
            return Err("source identity changed before exclusive lock was acquired".to_owned());
        }
        if SourceFileIdentity::inspect(path)? != locked_identity {
            return Err("source path changed while acquiring exclusive lock".to_owned());
        }

        Ok(Self {
            file,
            identity: locked_identity,
        })
    }

    pub fn identity(&self) -> &SourceFileIdentity {
        &self.identity
    }

    /// Return the exact descriptor held by this guard for procfs self-exclusion.
    pub fn raw_fd(&self) -> i32 {
        self.file.as_raw_fd()
    }

    /// Recheck both the held descriptor and pathname before a future operation.
    pub fn revalidate(&self, path: &Path) -> Result<(), String> {
        let metadata = self
            .file
            .metadata()
            .map_err(|error| format!("cannot revalidate locked source: {error}"))?;
        let current = SourceFileIdentity {
            device: metadata.dev(),
            inode: metadata.ino(),
            link_count: metadata.nlink(),
            size: metadata.len(),
            modified_seconds: metadata.mtime(),
            modified_nanoseconds: metadata.mtime_nsec(),
            changed_seconds: metadata.ctime(),
            changed_nanoseconds: metadata.ctime_nsec(),
        };
        if current != self.identity {
            return Err("locked source metadata changed during coordination".to_owned());
        }
        if SourceFileIdentity::inspect(path)? != self.identity {
            return Err("source pathname no longer identifies the locked file".to_owned());
        }
        Ok(())
    }
}

/// Result of a best-effort Linux /proc descriptor scan.
/// A negative result means only that no matching descriptor was observed
/// during this scan; it is not an exclusive lock and cannot prevent a new open.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OpenHandleInspection {
    MatchingProcessHandles {
        process_ids: Vec<u32>,
    },
    NoMatchingHandlesObserved,
    Inconclusive {
        inaccessible_processes: Vec<u32>,
        errors: Vec<String>,
    },
}

/// Inspect process file descriptors for references to the same device/inode.
/// The scan is read-only and does not open the QCOW2 image itself. Vanished
/// processes/descriptors are normal races; permission and I/O failures make
/// the result inconclusive. This must never be used as a mutation lock.
pub fn inspect_linux_open_handles(source: &SourceFileIdentity) -> OpenHandleInspection {
    inspect_linux_open_handles_at(source, Path::new("/proc"), None)
}

/// Inspect handles while excluding only the exact descriptor owned by the lock.
/// Other descriptors in the worker process remain visible and are reported.
pub fn inspect_linux_open_handles_with_lock(
    source: &SourceFileIdentity,
    lock: &SourceFileLock,
) -> OpenHandleInspection {
    inspect_linux_open_handles_at(
        source,
        Path::new("/proc"),
        Some((std::process::id(), lock.raw_fd() as u32)),
    )
}

fn inspect_linux_open_handles_at(
    source: &SourceFileIdentity,
    proc_root: &Path,
    ignored_descriptor: Option<(u32, u32)>,
) -> OpenHandleInspection {
    use std::os::unix::fs::MetadataExt;

    let processes = match std::fs::read_dir(proc_root) {
        Ok(entries) => entries,
        Err(error) => {
            return OpenHandleInspection::Inconclusive {
                inaccessible_processes: Vec::new(),
                errors: vec![format!("cannot enumerate procfs: {error}")],
            };
        }
    };

    let mut matching = Vec::new();
    let mut inaccessible = Vec::new();
    let mut errors = Vec::new();

    for entry in processes {
        let entry = match entry {
            Ok(entry) => entry,
            Err(error) => {
                errors.push(format!("cannot read procfs entry: {error}"));
                continue;
            }
        };
        let Some(pid) = entry
            .file_name()
            .to_str()
            .and_then(|name| name.parse::<u32>().ok())
        else {
            continue;
        };
        let fd_dir = entry.path().join("fd");
        let descriptors = match std::fs::read_dir(&fd_dir) {
            Ok(descriptors) => descriptors,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => {
                inaccessible.push(pid);
                continue;
            }
            Err(error) => {
                errors.push(format!("cannot inspect descriptors for pid {pid}: {error}"));
                continue;
            }
        };

        let mut found = false;
        for descriptor in descriptors {
            let descriptor = match descriptor {
                Ok(descriptor) => descriptor,
                Err(error) => {
                    errors.push(format!("cannot read descriptor for pid {pid}: {error}"));
                    continue;
                }
            };
            let descriptor_number = descriptor
                .file_name()
                .to_str()
                .and_then(|name| name.parse::<u32>().ok());
            if ignored_descriptor == descriptor_number.map(|fd| (pid, fd)) {
                continue;
            }
            match std::fs::metadata(descriptor.path()) {
                Ok(metadata)
                    if metadata.dev() == source.device && metadata.ino() == source.inode =>
                {
                    found = true;
                    break;
                }
                Ok(_) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => {
                    inaccessible.push(pid);
                    break;
                }
                Err(error) => {
                    errors.push(format!(
                        "cannot inspect a descriptor for pid {pid}: {error}"
                    ));
                }
            }
        }
        if found {
            matching.push(pid);
        }
    }

    matching.sort_unstable();
    matching.dedup();
    inaccessible.sort_unstable();
    inaccessible.dedup();

    if !matching.is_empty() {
        OpenHandleInspection::MatchingProcessHandles {
            process_ids: matching,
        }
    } else if inaccessible.is_empty() && errors.is_empty() {
        OpenHandleInspection::NoMatchingHandlesObserved
    } else {
        OpenHandleInspection::Inconclusive {
            inaccessible_processes: inaccessible,
            errors,
        }
    }
}

/// Versioned envelope for durable source-file fingerprints.
/// Unknown versions are rejected rather than interpreted as current metadata.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceFileFingerprint {
    pub version: u32,
    pub identity: SourceFileIdentity,
}

impl SourceFileFingerprint {
    pub const CURRENT_VERSION: u32 = 1;

    pub fn encode(identity: SourceFileIdentity) -> Result<String, String> {
        serde_json::to_string(&Self {
            version: Self::CURRENT_VERSION,
            identity,
        })
        .map_err(|error| format!("cannot serialize versioned source fingerprint: {error}"))
    }

    pub fn decode(value: &str) -> Result<Self, String> {
        let fingerprint: Self = serde_json::from_str(value)
            .map_err(|error| format!("stored source fingerprint is invalid: {error}"))?;
        if fingerprint.version != Self::CURRENT_VERSION {
            return Err(format!(
                "unsupported source fingerprint version: {}",
                fingerprint.version
            ));
        }
        Ok(fingerprint)
    }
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
        SourceFileFingerprint::encode(self.clone())
    }

    /// Compare current metadata with a previously stored identity.
    /// Invalid or legacy fingerprints are errors and must fail closed.
    pub fn matches_fingerprint(path: &Path, fingerprint: &str) -> Result<bool, String> {
        let expected = SourceFileFingerprint::decode(fingerprint)?;
        Ok(Self::inspect(path)? == expected.identity)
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

/// Collect the machine, disk and source-file identity evidence available
/// from the latest read-only inventory snapshot. Unknown checks remain false:
/// this function never infers that a file is unused, and never inspects backup
/// or staging artifacts.
pub fn collect_identity_evidence(
    inventory: &super::machine_inventory::MachineInventory,
    machine_uuid: &str,
    disk_target: &str,
    source_path: &str,
    expected_fingerprint: &str,
) -> RecoveryEvidence {
    use super::machine_inventory::MachineTrust;

    let mut evidence = RecoveryEvidence::default();

    let Some(machine) = inventory
        .machines
        .iter()
        .find(|machine| machine.id == machine_uuid)
    else {
        return evidence;
    };

    evidence.machine_uuid_matches = machine.id == machine_uuid;
    evidence.machine_is_verified_boxes_domain = machine.trust == MachineTrust::BoxesCreated;
    evidence.machine_is_inactive = !machine.active;
    evidence.machine_persistence_confirmed = machine.persistent == Some(true);

    let Some(disk) = machine.disks.iter().find(|disk| disk.id == disk_target) else {
        return evidence;
    };

    evidence.disk_target_matches = disk.attachment.target_device.as_deref() == Some(disk_target);
    evidence.disk_source_matches = disk.attachment.source.as_deref() == Some(source_path);
    evidence.disk_is_declared_writable_qcow2 = disk.declared_candidate;

    if evidence.disk_source_matches {
        if let Ok(identity) = SourceFileIdentity::inspect(Path::new(source_path)) {
            evidence.source_is_regular_file = true;
            evidence.source_is_not_symlink = true;
            evidence.source_fingerprint_matches = identity
                .to_fingerprint()
                .ok()
                .is_some_and(|current| current == expected_fingerprint);
        }
    }

    // There is not yet a race-safe external-process/open-handle inspector.
    // Keep this false until the worker can prove it using OS-level checks.
    evidence.source_has_no_external_open_handles = false;

    // Artifact inspection is a separate future phase and must not be inferred
    // from a valid source file or the presence of a backup filename.
    evidence.staging_artifacts_inspected = false;
    evidence.backup_integrity_verified = false;
    evidence.staging_integrity_verified = false;

    evidence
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
    fn source_fingerprint_is_versioned_and_rejects_unknown_versions() {
        let identity = SourceFileIdentity {
            device: 1,
            inode: 2,
            link_count: 1,
            size: 3,
            modified_seconds: 4,
            modified_nanoseconds: 5,
            changed_seconds: 6,
            changed_nanoseconds: 7,
        };
        let encoded = SourceFileFingerprint::encode(identity.clone()).unwrap();
        let decoded = SourceFileFingerprint::decode(&encoded).unwrap();
        assert_eq!(decoded.version, SourceFileFingerprint::CURRENT_VERSION);
        assert_eq!(decoded.identity, identity);

        let unsupported = encoded.replace("\"version\":1", "\"version\":999");
        assert!(SourceFileFingerprint::decode(&unsupported).is_err());
        assert!(SourceFileFingerprint::decode("legacy-fingerprint").is_err());
    }

    #[test]
    fn source_identity_rejects_directories_and_invalid_fingerprints() {
        let directory = temporary_path("directory");
        std::fs::create_dir(&directory).unwrap();
        assert!(SourceFileIdentity::inspect(&directory).is_err());
        assert!(SourceFileIdentity::matches_fingerprint(&directory, "legacy-fingerprint").is_err());
        std::fs::remove_dir(directory).unwrap();
    }

    #[test]
    fn collected_evidence_matches_verified_inventory_and_source_metadata() {
        use super::super::boxes_discovery::{DiskAttachment, DiskDeviceType, DiskSourceType};
        use super::super::machine_inventory::{
            Machine, MachineDisk, MachineInventory, MachineTrust,
        };

        let path = temporary_path("inventory-source");
        std::fs::write(&path, b"source identity").unwrap();
        let fingerprint = SourceFileIdentity::inspect(&path)
            .unwrap()
            .to_fingerprint()
            .unwrap();
        let path_text = path.to_string_lossy().into_owned();

        let inventory = MachineInventory {
            connection_uri: "qemu+unix:///session".to_owned(),
            machines: vec![Machine {
                id: "machine-uuid".to_owned(),
                name: "test-machine".to_owned(),
                active: false,
                persistent: Some(true),
                trust: MachineTrust::BoxesCreated,
                disks: vec![MachineDisk {
                    id: "vda".to_owned(),
                    attachment: DiskAttachment {
                        source_type: DiskSourceType::File,
                        source: Some(path_text.clone()),
                        device_type: DiskDeviceType::Disk,
                        target_device: Some("vda".to_owned()),
                        target_bus: Some("virtio".to_owned()),
                        driver_format: Some("qcow2".to_owned()),
                        read_only: false,
                    },
                    declared_candidate: true,
                }],
            }],
            issues: Vec::new(),
        };

        let evidence =
            collect_identity_evidence(&inventory, "machine-uuid", "vda", &path_text, &fingerprint);

        assert!(evidence.machine_uuid_matches);
        assert!(evidence.machine_is_verified_boxes_domain);
        assert!(evidence.machine_is_inactive);
        assert!(evidence.machine_persistence_confirmed);
        assert!(evidence.disk_target_matches);
        assert!(evidence.disk_source_matches);
        assert!(evidence.disk_is_declared_writable_qcow2);
        assert!(evidence.source_is_regular_file);
        assert!(evidence.source_is_not_symlink);
        assert!(evidence.source_fingerprint_matches);
        assert!(!evidence.source_has_no_external_open_handles);
        assert!(!evidence.staging_artifacts_inspected);

        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn collected_evidence_fails_closed_for_wrong_machine_or_disk() {
        use super::super::machine_inventory::MachineInventory;
        let inventory = MachineInventory {
            connection_uri: "qemu+unix:///session".to_owned(),
            machines: Vec::new(),
            issues: Vec::new(),
        };

        let evidence = collect_identity_evidence(
            &inventory,
            "unknown-machine",
            "vda",
            "/nonexistent/source.qcow2",
            "untrusted-fingerprint",
        );

        assert_eq!(evidence, RecoveryEvidence::default());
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
    fn open_handle_scan_ignores_only_the_exact_worker_lock_descriptor() {
        use std::os::unix::fs::symlink;

        let path = temporary_path("ignored-lock-fd");
        let proc_root = temporary_path("proc-fixture");
        std::fs::write(&path, b"descriptor inspection").unwrap();
        let identity = SourceFileIdentity::inspect(&path).unwrap();
        let lock = SourceFileLock::acquire(&path, &identity).unwrap();

        let fd_dir = proc_root
            .join(std::process::id().to_string())
            .join("fd");
        std::fs::create_dir_all(&fd_dir).unwrap();
        let lock_fd_path = fd_dir.join(lock.raw_fd().to_string());
        symlink(&path, &lock_fd_path).unwrap();

        let ignored = inspect_linux_open_handles_at(
            &identity,
            &proc_root,
            Some((std::process::id(), lock.raw_fd() as u32)),
        );
        assert_eq!(ignored, OpenHandleInspection::NoMatchingHandlesObserved);

        let second_fd_path = fd_dir.join((lock.raw_fd() + 1).to_string());
        symlink(&path, &second_fd_path).unwrap();
        let detected = inspect_linux_open_handles_at(
            &identity,
            &proc_root,
            Some((std::process::id(), lock.raw_fd() as u32)),
        );
        assert_eq!(
            detected,
            OpenHandleInspection::MatchingProcessHandles {
                process_ids: vec![std::process::id()]
            }
        );

        drop(lock);
        std::fs::remove_dir_all(proc_root).unwrap();
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn empty_evidence_fails_closed() {
        assert!(matches!(
            assess_recovery(&RecoveryEvidence::default()),
            RecoveryAssessment::ManualInterventionRequired { .. }
        ));
    }
}
