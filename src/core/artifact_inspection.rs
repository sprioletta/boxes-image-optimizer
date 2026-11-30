//! Read-only inspection primitives for explicitly recorded recovery artifacts.
//!
//! This phase inspects filesystem metadata only. It does not discover files by
//! guessing names, follow symlinks, read image contents, hash large images,
//! modify files, or authorize recovery. Artifact paths must come from a future
//! durable worker-owned artifact manifest.

use serde::Serialize;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

pub const ARTIFACT_INSPECTION_API_VERSION: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ArtifactKind {
    Backup,
    StagingImage,
    RollbackImage,
    TemporaryDirectory,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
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

/// Inspect one exact path supplied by a trusted durable artifact manifest.
/// Uses symlink_metadata, so the final path component is never followed.
/// A successful result proves metadata shape only, not content integrity.
pub fn inspect_artifact(path: &Path, kind: ArtifactKind) -> ArtifactInspection {
    let mut result = ArtifactInspection {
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
    };

    let metadata = match std::fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            result.status = ArtifactStatus::Missing;
            result.reason = Some("artifact path does not exist".to_owned());
            return result;
        }
        Err(error) => {
            result.reason = Some(format!("cannot inspect artifact metadata: {error}"));
            return result;
        }
    };

    if metadata.file_type().is_symlink() {
        result.status = ArtifactStatus::SymlinkRejected;
        result.reason = Some("artifact path is a symbolic link; it was not followed".to_owned());
        return result;
    }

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
