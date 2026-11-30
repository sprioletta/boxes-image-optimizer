//! Read-only inspection primitives for explicitly recorded recovery artifacts.
//!
//! This phase inspects filesystem metadata only. It does not discover files by
//! guessing names, follow symlinks, read image contents, hash large images,
//! modify files, or authorize recovery. Artifact paths must come from the
//! durable worker-owned artifact manifest. Every path component is opened
//! relative to a directory descriptor with O_NOFOLLOW; this report is evidence,
//! not authorization.

use super::job_store::ArtifactRecord;
use serde::{Deserialize, Serialize};
use std::ffi::CString;
use std::fs::File;
use std::io;
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};

pub const ARTIFACT_INSPECTION_API_VERSION: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ArtifactKind {
    Backup,
    StagingImage,
    RollbackImage,
    TemporaryDirectory,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ArtifactStatus {
    VerifiedRegularFileMetadata,
    VerifiedDirectoryMetadata,
    Missing,
    SymlinkRejected,
    NotRegularFile,
    NotDirectory,
    MultipleHardLinks,
    InspectionFailed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtifactInspectionReport {
    pub api_version: u32,
    pub job_id: String,
    pub entries: Vec<ArtifactInspectionEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtifactInspectionEntry {
    pub artifact_id: String,
    pub inspection: ArtifactInspection,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtifactInspection {
    pub api_version: u32,
    pub path: PathBuf,
    pub kind: ArtifactKind,
    pub status: ArtifactStatus,
    pub device: Option<u64>,
    pub inode: Option<u64>,
    pub link_count: Option<u64>,
    pub size_bytes: Option<u64>,
    pub modified_seconds: Option<i64>,
    pub modified_nanoseconds: Option<i64>,
    pub changed_seconds: Option<i64>,
    pub changed_nanoseconds: Option<i64>,
    pub reason: Option<String>,
}

/// Inspect only records belonging to the requested job. This function
/// performs metadata-only filesystem queries and never changes artifact files.
/// Records with a mismatched job ID are represented as failed evidence without
/// touching their paths.
pub fn inspect_manifest(job_id: &str, artifacts: &[ArtifactRecord]) -> ArtifactInspectionReport {
    let entries = artifacts
        .iter()
        .map(|artifact| {
            let inspection = if artifact.job_id != job_id {
                let mut rejected = empty_inspection(Path::new(&artifact.path), artifact.kind);
                rejected.reason = Some("artifact record belongs to a different job".to_owned());
                rejected
            } else if !Path::new(&artifact.path).is_absolute() {
                let mut rejected = empty_inspection(Path::new(&artifact.path), artifact.kind);
                rejected.reason = Some("manifest artifact path is not absolute".to_owned());
                rejected
            } else {
                inspect_artifact(Path::new(&artifact.path), artifact.kind)
            };
            ArtifactInspectionEntry {
                artifact_id: artifact.id.clone(),
                inspection,
            }
        })
        .collect();

    ArtifactInspectionReport {
        api_version: ARTIFACT_INSPECTION_API_VERSION,
        job_id: job_id.to_owned(),
        entries,
    }
}

fn empty_inspection(path: &Path, kind: ArtifactKind) -> ArtifactInspection {
    ArtifactInspection {
        api_version: ARTIFACT_INSPECTION_API_VERSION,
        path: path.to_path_buf(),
        kind,
        status: ArtifactStatus::InspectionFailed,
        device: None,
        inode: None,
        link_count: None,
        size_bytes: None,
        modified_seconds: None,
        modified_nanoseconds: None,
        changed_seconds: None,
        changed_nanoseconds: None,
        reason: None,
    }
}

enum SafeOpenError {
    Io(io::Error),
    Symlink,
    ParentNotDirectory,
    InvalidPath(&'static str),
}

/// Open an absolute path one component at a time. O_PATH avoids blocking on
/// special files, O_NOFOLLOW prevents symlink traversal, and retaining each
/// directory descriptor prevents a path-component swap from redirecting a
/// later lookup. The returned descriptor refers to the exact inspected inode.
fn open_path_without_symlinks(path: &Path) -> Result<File, SafeOpenError> {
    if !path.is_absolute() {
        return Err(SafeOpenError::InvalidPath("artifact path is not absolute"));
    }

    let mut components = Vec::new();
    for component in path.components() {
        match component {
            Component::RootDir | Component::CurDir => {}
            Component::Normal(name) => components.push(name),
            Component::ParentDir => {
                return Err(SafeOpenError::InvalidPath(
                    "artifact path contains a parent-directory component",
                ));
            }
            Component::Prefix(_) => {
                return Err(SafeOpenError::InvalidPath(
                    "artifact path contains an unsupported prefix",
                ));
            }
        }
    }

    if components.is_empty() {
        return Err(SafeOpenError::InvalidPath(
            "artifact path does not identify a filesystem entry",
        ));
    }

    let mut directory = File::open("/").map_err(SafeOpenError::Io)?;

    for (index, component) in components.iter().enumerate() {
        let name = CString::new(component.as_bytes()).map_err(|_| {
            SafeOpenError::InvalidPath("artifact path component contains a NUL byte")
        })?;
        let descriptor = unsafe {
            libc::openat(
                directory.as_raw_fd(),
                name.as_ptr(),
                libc::O_PATH | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            )
        };
        if descriptor < 0 {
            return Err(SafeOpenError::Io(io::Error::last_os_error()));
        }

        let opened = unsafe { File::from_raw_fd(descriptor) };
        let metadata = opened.metadata().map_err(SafeOpenError::Io)?;
        if metadata.file_type().is_symlink() {
            return Err(SafeOpenError::Symlink);
        }

        let is_final_component = index + 1 == components.len();
        if !is_final_component && !metadata.is_dir() {
            return Err(SafeOpenError::ParentNotDirectory);
        }

        if is_final_component {
            return Ok(opened);
        }
        directory = opened;
    }

    Err(SafeOpenError::InvalidPath(
        "artifact path does not identify a filesystem entry",
    ))
}

/// Inspect one exact path supplied by a trusted durable artifact manifest.
/// All components are opened without following symlinks. A successful result
/// proves metadata shape only, not content integrity.
pub fn inspect_artifact(path: &Path, kind: ArtifactKind) -> ArtifactInspection {
    let mut result = empty_inspection(path, kind);

    let file = match open_path_without_symlinks(path) {
        Ok(file) => file,
        Err(SafeOpenError::Io(error)) if error.kind() == io::ErrorKind::NotFound => {
            result.status = ArtifactStatus::Missing;
            result.reason = Some("artifact path does not exist".to_owned());
            return result;
        }
        Err(SafeOpenError::Symlink) => {
            result.status = ArtifactStatus::SymlinkRejected;
            result.reason =
                Some("artifact path contains a symbolic link; it was not followed".to_owned());
            return result;
        }
        Err(SafeOpenError::ParentNotDirectory) => {
            result.reason = Some("an artifact parent path component is not a directory".to_owned());
            return result;
        }
        Err(SafeOpenError::InvalidPath(reason)) => {
            result.reason = Some(reason.to_owned());
            return result;
        }
        Err(SafeOpenError::Io(error)) => {
            result.reason = Some(format!("cannot safely open artifact metadata: {error}"));
            return result;
        }
    };

    let metadata = match file.metadata() {
        Ok(metadata) => metadata,
        Err(error) => {
            result.reason = Some(format!("cannot inspect opened artifact metadata: {error}"));
            return result;
        }
    };

    match kind {
        ArtifactKind::TemporaryDirectory => {
            if !metadata.file_type().is_dir() {
                result.status = ArtifactStatus::NotDirectory;
                result.reason = Some("temporary artifact is not a directory".to_owned());
                return result;
            }
        }
        ArtifactKind::Backup | ArtifactKind::StagingImage | ArtifactKind::RollbackImage => {
            if !metadata.file_type().is_file() {
                result.status = ArtifactStatus::NotRegularFile;
                result.reason = Some("artifact is not a regular file".to_owned());
                return result;
            }
            if metadata.nlink() != 1 {
                result.status = ArtifactStatus::MultipleHardLinks;
                result.reason = Some(format!(
                    "artifact has {} hard links; exactly one is required",
                    metadata.nlink()
                ));
                return result;
            }
        }
    }

    result.status = if kind == ArtifactKind::TemporaryDirectory {
        ArtifactStatus::VerifiedDirectoryMetadata
    } else {
        ArtifactStatus::VerifiedRegularFileMetadata
    };
    result.device = Some(metadata.dev());
    result.inode = Some(metadata.ino());
    result.link_count = Some(metadata.nlink());
    result.size_bytes = Some(metadata.len());
    result.modified_seconds = Some(metadata.mtime());
    result.modified_nanoseconds = Some(metadata.mtime_nsec());
    result.changed_seconds = Some(metadata.ctime());
    result.changed_nanoseconds = Some(metadata.ctime_nsec());
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_path(label: &str) -> PathBuf {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!(
            "boxes-artifact-inspection-{label}-{}-{nonce}",
            std::process::id()
        ))
    }

    #[test]
    fn inspects_only_artifacts_bound_to_the_requested_job() {
        let path = temp_path("manifest-backup");
        std::fs::write(&path, b"manifest-artifact").unwrap();
        let record = ArtifactRecord {
            id: "artifact-1".to_owned(),
            job_id: "job-1".to_owned(),
            kind: ArtifactKind::Backup,
            path: path.to_string_lossy().into_owned(),
            recorded_at_ms: 1,
        };

        let report = inspect_manifest("job-1", std::slice::from_ref(&record));

        assert_eq!(report.api_version, ARTIFACT_INSPECTION_API_VERSION);
        assert_eq!(report.job_id, "job-1");
        assert_eq!(report.entries.len(), 1);
        assert_eq!(report.entries[0].artifact_id, "artifact-1");
        assert_eq!(
            report.entries[0].inspection.status,
            ArtifactStatus::VerifiedRegularFileMetadata
        );
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn rejects_manifest_entries_from_another_job_without_touching_the_path() {
        let path = temp_path("wrong-job");
        let record = ArtifactRecord {
            id: "artifact-foreign".to_owned(),
            job_id: "job-other".to_owned(),
            kind: ArtifactKind::Backup,
            path: path.to_string_lossy().into_owned(),
            recorded_at_ms: 1,
        };

        let report = inspect_manifest("job-requested", &[record]);

        assert_eq!(
            report.entries[0].inspection.status,
            ArtifactStatus::InspectionFailed
        );
        assert!(
            report.entries[0]
                .inspection
                .reason
                .as_deref()
                .unwrap()
                .contains("different job")
        );
        assert!(!path.exists());
    }

    #[test]
    fn rejects_relative_paths_in_manifest_without_resolving_them() {
        let record = ArtifactRecord {
            id: "artifact-relative".to_owned(),
            job_id: "job-1".to_owned(),
            kind: ArtifactKind::Backup,
            path: "relative/backup.qcow2".to_owned(),
            recorded_at_ms: 1,
        };

        let report = inspect_manifest("job-1", &[record]);

        assert_eq!(
            report.entries[0].inspection.status,
            ArtifactStatus::InspectionFailed
        );
        assert!(
            report.entries[0]
                .inspection
                .reason
                .as_deref()
                .unwrap()
                .contains("not absolute")
        );
    }

    #[test]
    fn inspects_regular_backup_metadata_without_reading_contents() {
        let path = temp_path("backup");
        std::fs::write(&path, b"opaque-test-data").unwrap();

        let report = inspect_artifact(&path, ArtifactKind::Backup);

        assert_eq!(report.status, ArtifactStatus::VerifiedRegularFileMetadata);
        assert_eq!(report.size_bytes, Some(16));
        assert_eq!(report.link_count, Some(1));
        assert!(report.inode.is_some());
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn rejects_symlink_without_following_it() {
        let target = temp_path("target");
        let link = temp_path("link");
        std::fs::write(&target, b"target").unwrap();
        std::os::unix::fs::symlink(&target, &link).unwrap();

        let report = inspect_artifact(&link, ArtifactKind::Backup);

        assert_eq!(report.status, ArtifactStatus::SymlinkRejected);
        assert!(report.inode.is_none());
        std::fs::remove_file(link).unwrap();
        std::fs::remove_file(target).unwrap();
    }

    #[test]
    fn rejects_symlink_in_parent_component_without_following_it() {
        let target_directory = temp_path("parent-target");
        let symlink_directory = temp_path("parent-link");
        std::fs::create_dir(&target_directory).unwrap();
        std::fs::write(target_directory.join("backup.qcow2"), b"opaque").unwrap();
        std::os::unix::fs::symlink(&target_directory, &symlink_directory).unwrap();

        let report = inspect_artifact(
            &symlink_directory.join("backup.qcow2"),
            ArtifactKind::Backup,
        );

        assert_eq!(report.status, ArtifactStatus::SymlinkRejected);
        assert!(report.inode.is_none());
        std::fs::remove_file(&symlink_directory).unwrap();
        std::fs::remove_file(target_directory.join("backup.qcow2")).unwrap();
        std::fs::remove_dir(target_directory).unwrap();
    }

    #[test]
    fn rejects_parent_components_in_artifact_paths() {
        let path = PathBuf::from("/tmp/../etc/passwd");

        let report = inspect_artifact(&path, ArtifactKind::Backup);

        assert_eq!(report.status, ArtifactStatus::InspectionFailed);
        assert!(
            report
                .reason
                .as_deref()
                .unwrap()
                .contains("parent-directory")
        );
    }

    #[test]
    fn reports_missing_artifact_without_creating_it() {
        let path = temp_path("missing");

        let report = inspect_artifact(&path, ArtifactKind::StagingImage);

        assert_eq!(report.status, ArtifactStatus::Missing);
        assert!(!path.exists());
    }

    #[test]
    fn requires_directory_for_temporary_directory_artifacts() {
        let path = temp_path("not-directory");
        std::fs::write(&path, b"x").unwrap();

        let report = inspect_artifact(&path, ArtifactKind::TemporaryDirectory);

        assert_eq!(report.status, ArtifactStatus::NotDirectory);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn inspects_private_temporary_directory_metadata() {
        let path = temp_path("directory");
        std::fs::create_dir(&path).unwrap();

        let report = inspect_artifact(&path, ArtifactKind::TemporaryDirectory);

        assert_eq!(report.status, ArtifactStatus::VerifiedDirectoryMetadata);
        assert!(report.inode.is_some());
        std::fs::remove_dir(path).unwrap();
    }
}
