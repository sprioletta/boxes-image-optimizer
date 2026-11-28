//! Read-only discovery and format inspection of virtual disk image files.
//!
//! Files are inspected with `qemu-img info`. No image is opened for writing,
//! modified, locked, or converted by this module.

use std::collections::HashSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Maximum recursive depth used by the default discovery workflow.
pub const DEFAULT_MAX_DEPTH: usize = 8;

/// A recognized virtual disk image container format.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ImageFormat {
    Qcow,
    Qcow2,
    Raw,
    Vdi,
    Vmdk,
    Vhd,
    Vhdx,
}

impl ImageFormat {
    /// Identify a format reported by QEMU.
    fn from_qemu_format(format: &str) -> Option<Self> {
        match format.to_ascii_lowercase().as_str() {
            "qcow" => Some(Self::Qcow),
            "qcow2" => Some(Self::Qcow2),
            "raw" => Some(Self::Raw),
            "vdi" => Some(Self::Vdi),
            "vmdk" => Some(Self::Vmdk),
            "vpc" | "vhd" => Some(Self::Vhd),
            "vhdx" => Some(Self::Vhdx),
            _ => None,
        }
    }

    /// Whether the extension is sufficient to consider a raw image.
    ///
    /// Raw images have no identifying header. An arbitrary file can therefore
    /// be reported as raw by QEMU; require an explicit raw-image extension.
    fn has_explicit_raw_extension(path: &Path) -> bool {
        path.extension()
            .and_then(|extension| extension.to_str())
            .is_some_and(|extension| {
                matches!(extension.to_ascii_lowercase().as_str(), "img" | "raw")
            })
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

/// A discovered regular file with a format verified by QEMU.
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

/// Discover image files below the supplied roots and verify their format with
/// `qemu-img info --output=json`.
///
/// All regular files are inspected, including files without extensions and
/// backup-style names such as `.bak`. Unknown files are ignored. Symbolic
/// links are not followed.
pub fn discover_images(roots: &[PathBuf], max_depth: usize) -> DiscoveryReport {
    discover_images_with_inspector(roots, max_depth, inspect_with_qemu)
}

fn inspect_with_qemu(path: &Path) -> Result<Option<ImageFormat>, String> {
    let output = Command::new("qemu-img")
        .arg("info")
        .arg("--output=json")
        .arg(path)
        .output()
        .map_err(|error| format!("could not start qemu-img: {error}"))?;

    if !output.status.success() {
        // Most files in a disk-image directory are not necessarily images.
        // A failed probe is an ordinary non-match, not a filesystem failure.
        return Ok(None);
    }

    let metadata: serde_json::Value = serde_json::from_slice(&output.stdout)
        .map_err(|error| format!("qemu-img returned invalid JSON: {error}"))?;

    let Some(format_name) = metadata.get("format").and_then(serde_json::Value::as_str) else {
        return Ok(None);
    };

    let Some(format) = ImageFormat::from_qemu_format(format_name) else {
        return Ok(None);
    };

    if format == ImageFormat::Raw && !ImageFormat::has_explicit_raw_extension(path) {
        return Ok(None);
    }

    Ok(Some(format))
}

fn discover_images_with_inspector<F>(
    roots: &[PathBuf],
    max_depth: usize,
    mut inspector: F,
) -> DiscoveryReport
where
    F: FnMut(&Path) -> Result<Option<ImageFormat>, String>,
{
    let mut report = DiscoveryReport::default();
    let mut seen = HashSet::new();

    for root in roots {
        scan_path(root, 0, max_depth, &mut seen, &mut inspector, &mut report);
    }

    report.candidates.sort_by(|left, right| left.path.cmp(&right.path));
    report.issues.sort_by(|left, right| left.path.cmp(&right.path));
    report
}

fn scan_path<F>(
    path: &Path,
    depth: usize,
    max_depth: usize,
    seen: &mut HashSet<PathBuf>,
    inspector: &mut F,
    report: &mut DiscoveryReport,
) where
    F: FnMut(&Path) -> Result<Option<ImageFormat>, String>,
{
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
        if seen.insert(path.to_path_buf()) {
            match inspector(path) {
                Ok(Some(format)) => report.candidates.push(ImageCandidate {
                    path: path.to_path_buf(),
                    format,
                    file_size: metadata.len(),
                }),
                Ok(None) => {}
                Err(message) => report.issues.push(DiscoveryIssue {
                    path: path.to_path_buf(),
                    message,
                }),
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
                        scan_path(&child_path, depth + 1, max_depth, seen, inspector, report);
                    }
                } else if child_metadata.is_file() {
                    scan_path(&child_path, depth + 1, max_depth, seen, inspector, report);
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
    use super::{discover_images_with_inspector, ImageFormat};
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
    fn maps_qemu_formats() {
        assert_eq!(ImageFormat::from_qemu_format("qcow2"), Some(ImageFormat::Qcow2));
        assert_eq!(ImageFormat::from_qemu_format("vdi"), Some(ImageFormat::Vdi));
        assert_eq!(ImageFormat::from_qemu_format("vpc"), Some(ImageFormat::Vhd));
        assert_eq!(ImageFormat::from_qemu_format("unknown"), None);
    }

    #[test]
    fn discovers_extensionless_and_backup_images() {
        let temp = TestDirectory::new();
        let extensionless = temp.path().join("fedora-unkno");
        let backup = temp.path().join("fedora-unkno.bak");
        let ordinary = temp.path().join("notes.txt");
        fs::write(&extensionless, b"qcow image").expect("write image");
        fs::write(&backup, b"qcow backup").expect("write backup");
        fs::write(&ordinary, b"text").expect("write text");

        let report = discover_images_with_inspector(
            &[temp.path().to_path_buf()],
            4,
            |path| {
                if path == extensionless || path == backup {
                    Ok(Some(ImageFormat::Qcow2))
                } else {
                    Ok(None)
                }
            },
        );

        assert_eq!(report.candidates.len(), 2);
        assert_eq!(report.candidates[0].format, ImageFormat::Qcow2);
        assert!(report.issues.is_empty());
    }

    #[test]
    fn reports_missing_roots_without_panicking() {
        let missing = std::env::temp_dir().join(format!(
            "boxes-image-optimizer-missing-{}",
            std::process::id()
        ));
        let report = discover_images_with_inspector(
            std::slice::from_ref(&missing),
            2,
            |_| Ok(None),
        );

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

        let report = discover_images_with_inspector(
            &[temp.path().to_path_buf()],
            1,
            |_| Ok(Some(ImageFormat::Qcow2)),
        );

        assert_eq!(report.candidates.len(), 2);
        assert!(
            report
                .candidates
                .iter()
                .all(|item| !item.path.ends_with("two.qcow2"))
        );
    }
}
