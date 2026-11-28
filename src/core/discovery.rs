//! Read-only discovery of virtual disk image files.
//!
//! This module only enumerates regular files by extension. It does not open,
//! parse, lock, modify, or execute anything against a disk image.

use std::collections::HashSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// Maximum recursive depth used by the default discovery workflow.
pub const DEFAULT_MAX_DEPTH: usize = 8;

/// A recognized virtual disk image container format.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ImageFormat {
    Qcow, Qcow2, Raw, Vdi, Vmdk, Vhd, Vhdx,
}

impl ImageFormat {
    /// Identify a supported format from a file extension.
    pub fn from_path(path: &Path) -> Option<Self> {
        let extension = path.extension()?.to_str()?.to_ascii_lowercase();
        match extension.as_str() {
            "qcow" => Some(Self::Qcow),
            "qcow2" => Some(Self::Qcow2),
            "img" | "raw" => Some(Self::Raw),
            "vdi" => Some(Self::Vdi),
            "vmdk" => Some(Self::Vmdk),
            "vhd" => Some(Self::Vhd),
            "vhdx" => Some(Self::Vhdx),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Qcow => "QCOW",
            Self::Qcow2 => "QCOW2",
            Self::Raw => "RAW",
            Self::Vdi => "VDI",
            Self::Vmdk => "VMDK",
            Self::Vhd => "VHD",
            Self::Vhdx => "VHDX",
        }
    }
}

/// A discovered regular file with a recognized image extension.
///
/// Extension-based classification is preliminary. A later read-only
/// inspection stage must verify the file's actual format.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImageCandidate {
    pub path: PathBuf,
    pub format: ImageFormat,
    pub file_size: u64,
}

/// A non-fatal problem encountered while scanning a location.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoveryIssue {
    pub path: PathBuf,
    pub message: String,
}

/// Results from a read-only discovery pass.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DiscoveryReport {
    pub candidates: Vec<ImageCandidate>,
    pub issues: Vec<DiscoveryIssue>,
}

/// Discover image candidates below the supplied roots.
///
/// Only regular files with recognized extensions are returned. Symbolic
/// links are deliberately not followed. max_depth limits directory
/// recursion below each root; zero scans only files directly in each root.
pub fn discover_images(roots: &[PathBuf], max_depth: usize) -> DiscoveryReport {
    let mut report = DiscoveryReport::default();
    let mut seen = HashSet::new();

    for root in roots {
        scan_path(root, 0, max_depth, &mut seen, &mut report);
    }

    report.candidates.sort_by(|left, right| left.path.cmp(&right.path));
    report.issues.sort_by(|left, right| left.path.cmp(&right.path));
    report
}

fn scan_path(
    path: &Path,
    depth: usize,
    max_depth: usize,
    seen: &mut HashSet<PathBuf>,
    report: &mut DiscoveryReport,
) {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) => {
            record_io_issue(path, error, report);
            return;
        }
    };

    if metadata.file_type().is_symlink() {
        return;
    }

    if metadata.is_file() {
        if let Some(format) = ImageFormat::from_path(path) {
            if seen.insert(path.to_path_buf()) {
                report.candidates.push(ImageCandidate {
                    path: path.to_path_buf(),
                    format,
                    file_size: metadata.len(),
                });
            }
        }
        return;
    }

    if !metadata.is_dir() || depth > max_depth {
        return;
    }

    let entries = match fs::read_dir(path) {
        Ok(entries) => entries,
        Err(error) => {
            record_io_issue(path, error, report);
            return;
        }
    };

    for entry in entries {
        match entry {
            Ok(entry) => {
                let child_path = entry.path();
                let child_metadata = match fs::symlink_metadata(&child_path) {
                    Ok(metadata) => metadata,
                    Err(error) => {
                        record_io_issue(&child_path, error, report);
                        continue;
                    }
                };

                if child_metadata.file_type().is_symlink() {
                    continue;
                }

                if child_metadata.is_dir() {
                    if depth < max_depth {
                        scan_path(&child_path, depth + 1, max_depth, seen, report);
                    }
                } else if child_metadata.is_file() {
                    scan_path(&child_path, depth + 1, max_depth, seen, report);
                }
            }
            Err(error) => report.issues.push(DiscoveryIssue {
                path: path.to_path_buf(),
                message: error.to_string(),
            }),
        }
    }
}

fn record_io_issue(path: &Path, error: io::Error, report: &mut DiscoveryReport) {
    report.issues.push(DiscoveryIssue {
        path: path.to_path_buf(),
        message: error.to_string(),
    });
}

#[cfg(test)]
mod tests {
    use super::{discover_images, ImageFormat};
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicUsize, Ordering};

    static NEXT_ID: AtomicUsize = AtomicUsize::new(0);

    struct TestDirectory(PathBuf);

    impl TestDirectory {
        fn new() -> Self {
            let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "boxes-image-optimizer-discovery-{}-{id}",
                std::process::id()
            ));
            fs::create_dir_all(&path).expect("create test directory");
            Self(path)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TestDirectory {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn recognizes_supported_extensions_case_insensitively() {
        assert_eq!(
            ImageFormat::from_path(&PathBuf::from("disk.QCOW2")),
            Some(ImageFormat::Qcow2)
        );
        assert_eq!(
            ImageFormat::from_path(&PathBuf::from("disk.img")),
            Some(ImageFormat::Raw)
        );
        assert_eq!(
            ImageFormat::from_path(&PathBuf::from("disk.vhdx")),
            Some(ImageFormat::Vhdx)
        );
        assert_eq!(ImageFormat::from_path(&PathBuf::from("notes.txt")), None);
    }

    #[test]
    fn discovers_supported_files_and_ignores_unrecognized_files() {
        let temp = TestDirectory::new();
        let nested = temp.path().join("nested");
        fs::create_dir_all(&nested).expect("create nested directory");
        fs::write(temp.path().join("fedora.qcow2"), b"test-image").expect("write image");
        fs::write(nested.join("windows.vdi"), b"vdi").expect("write image");
        fs::write(temp.path().join("readme.txt"), b"not an image").expect("write text");

        let report = discover_images(&[temp.path().to_path_buf()], 4);

        assert_eq!(report.candidates.len(), 2);
        assert!(report.issues.is_empty());
        assert_eq!(report.candidates[0].file_size, 10);
        assert_eq!(report.candidates[0].format, ImageFormat::Qcow2);
    }

    #[test]
    fn reports_missing_roots_without_panicking() {
        let missing = std::env::temp_dir().join(format!(
            "boxes-image-optimizer-missing-{}",
            std::process::id()
        ));
        let report = discover_images(std::slice::from_ref(&missing), 2);

        assert!(report.candidates.is_empty());
        assert_eq!(report.issues.len(), 1);
        assert_eq!(report.issues[0].path, missing);
    }

    #[test]
    fn respects_maximum_recursion_depth() {
        let temp = TestDirectory::new();
        let nested = temp.path().join("one").join("two");
        fs::create_dir_all(&nested).expect("create nested directories");
        fs::write(temp.path().join("root.qcow2"), b"root").expect("write root image");
        fs::write(temp.path().join("one").join("one.qcow2"), b"one").expect("write image");
        fs::write(nested.join("two.qcow2"), b"two").expect("write image");

        let report = discover_images(&[temp.path().to_path_buf()], 1);

        assert_eq!(report.candidates.len(), 2);
        assert!(
            report
                .candidates
                .iter()
                .all(|item| !item.path.ends_with("two.qcow2"))
        );
    }
}
