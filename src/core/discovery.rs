//! Read-only discovery and format inspection of virtual disk image files.
//!
//! Files are inspected with `qemu-img info`. No image is opened for writing,
//! modified, locked, or converted by this module.

use std::collections::{HashMap, HashSet};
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

/// Additional read-only metadata reported by qemu-img.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ImageDetails {
    pub virtual_size: Option<u64>,
    pub allocated_size: Option<u64>,
    pub backing_file: Option<String>,
    pub qcow2: Option<Qcow2Details>,
    /// Format-specific VMDK metadata reported by qemu-img info.
    pub vmdk: Option<VmdkDetails>,
    /// Internal QCOW2 snapshots reported by qemu-img info.
    /// None means QEMU did not provide a snapshot list.
    pub snapshots: Option<Vec<InternalSnapshot>>,
    /// Read-only validation findings for internal QCOW2 snapshots.
    pub snapshot_anomalies: Vec<String>,
    /// Read-only QCOW2 consistency-check result, when supported and available.
    pub consistency_check: Option<ImageConsistencyCheck>,
    /// Reason the consistency check could not be completed.
    pub consistency_check_issue: Option<String>,
    /// Full image/backing-file chain reported by qemu-img.
    pub backing_chain: Option<Vec<BackingChainLayer>>,
    /// Reason the backing chain could not be inspected, if applicable.
    pub backing_chain_issue: Option<String>,
    /// Read-only validation findings for the reported backing chain.
    pub backing_chain_anomalies: Vec<String>,
    pub space_analysis: Option<SpaceAnalysis>,
    pub space_analysis_issue: Option<String>,
}

/// Read-only allocation-map findings from `qemu-img map`.
///
/// These values describe preallocated extents, not guaranteed reclaimable bytes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SpaceAnalysis {
    pub data_bytes: u64,
    pub data_extents: u64,
    pub zero_bytes: u64,
    pub zero_extents: u64,
    pub unallocated_bytes: u64,
    pub unallocated_extents: u64,
    pub backing_chain_bytes: u64,
    pub backing_chain_extents: u64,
    pub preallocated_bytes: u64,
    pub preallocated_extents: u64,
}

/// One layer in the image and backing-file chain reported by QEMU.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BackingChainLayer {
    pub filename: String,
    pub format: Option<String>,
    pub virtual_size: Option<u64>,
    pub allocated_size: Option<u64>,
    pub backing_file: Option<String>,
    pub backing_format: Option<String>,
}

/// Read-only consistency-check results reported by `qemu-img check`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ImageConsistencyCheck {
    /// QEMU exit code: 0 consistent, 2 corrupted, 3 leaked clusters.
    pub exit_code: i32,
    pub image_end_offset: Option<u64>,
    pub total_clusters: Option<u64>,
    pub allocated_clusters: Option<u64>,
    pub fragmented_clusters: Option<u64>,
    pub compressed_clusters: Option<u64>,
    pub check_errors: Option<u64>,
    pub corruptions: Option<u64>,
    pub leaks: Option<u64>,
    /// Grouped diagnostic messages emitted on qemu-img check's standard error.
    pub diagnostics: Vec<ConsistencyDiagnostic>,
}

/// A grouped QEMU consistency-check diagnostic.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ConsistencyDiagnostic {
    pub category: String,
    pub count: u64,
    pub example: String,
}

/// Metadata for an internal QCOW2 snapshot reported by QEMU.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct InternalSnapshot {
    pub id: String,
    pub name: String,
    pub vm_state_size: Option<u64>,
    pub date_sec: Option<i64>,
    pub date_nsec: Option<u64>,
    pub vm_clock_sec: Option<u64>,
    pub vm_clock_nsec: Option<u64>,
}

/// Format-specific VMDK metadata, when QEMU provides it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct VmdkDetails {
    pub create_type: Option<String>,
}

/// Format-specific QCOW2 metadata, when QEMU provides it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Qcow2Details {
    pub compatibility: Option<String>,
    pub compression_type: Option<String>,
    pub lazy_refcounts: Option<bool>,
    pub refcount_bits: Option<u64>,
    pub corrupt: Option<bool>,
    pub extended_l2: Option<bool>,
}

/// A discovered regular file with its format and metadata verified by QEMU.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImageCandidate {
    pub path: PathBuf,
    pub format: ImageFormat,
    /// File length reported by filesystem metadata.
    pub file_size: u64,
    pub details: ImageDetails,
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

fn inspect_with_qemu(path: &Path) -> Result<Option<(ImageFormat, ImageDetails)>, String> {
    let output = Command::new("qemu-img")
        .arg("info")
        // Discovery only reads metadata. --force-share lets QEMU inspect an
        // image whose exclusive write lock is held by a running VM; the
        // optimizer independently refuses to modify images in use.
        .arg("--force-share")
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

    let mut details = parse_image_details(&metadata, format);
    if format == ImageFormat::Qcow2 {
        // qemu-img info --force-share is sufficient to identify and display an
        // active image. Do not run deeper diagnostics (check, map, backing-chain)
        // while another process has the image open: those commands may require
        // an exclusive/shared write lock and can produce misleading partial
        // results for a live disk. The UI separately reports the in-use state
        // and disables estimation and optimization.
        if crate::core::optimizer::ensure_image_not_in_use(path, None).is_err() {
            return Ok(Some((format, details)));
        }

        if let Some(snapshots) = &details.snapshots {
            details.snapshot_anomalies = analyze_internal_snapshots(snapshots);
        }
        match inspect_consistency(path) {
            Ok(check) => details.consistency_check = Some(check),
            Err(message) => details.consistency_check_issue = Some(message),
        }
        match inspect_space_map(path) {
            Ok(analysis) => details.space_analysis = Some(analysis),
            Err(message) => details.space_analysis_issue = Some(message),
        }
        match inspect_backing_chain(path) {
            Ok(chain) => {
                details.backing_chain_anomalies = analyze_backing_chain(&chain);
                details.backing_chain = Some(chain);
            }
            Err(message) => {
                details.backing_chain_issue = Some(message);
                if let Some(backing_file) = &details.backing_file {
                    let backing_path = PathBuf::from(backing_file);
                    let resolved_backing = if backing_path.is_absolute() {
                        backing_path
                    } else {
                        path.parent()
                            .unwrap_or_else(|| Path::new("."))
                            .join(backing_path)
                    };
                    if !resolved_backing.exists() {
                        details.backing_chain_anomalies.push(format!(
                            "Missing backing file referenced by {}: {}",
                            path.display(),
                            resolved_backing.display()
                        ));
                    }
                }
            }
        }
    }
    Ok(Some((format, details)))
}

fn inspect_backing_chain(path: &Path) -> Result<Vec<BackingChainLayer>, String> {
    let output = Command::new("qemu-img")
        .arg("info")
        .arg("--backing-chain")
        .arg("--output=json")
        .arg(path)
        .output()
        .map_err(|error| format!("could not start qemu-img backing-chain inspection: {error}"))?;

    if !output.status.success() {
        return Err("qemu-img could not inspect the backing-file chain".to_owned());
    }

    let metadata: serde_json::Value = serde_json::from_slice(&output.stdout)
        .map_err(|error| format!("qemu-img backing-chain output was invalid JSON: {error}"))?;
    parse_backing_chain(&metadata)
}

fn parse_backing_chain(metadata: &serde_json::Value) -> Result<Vec<BackingChainLayer>, String> {
    let layers = metadata.as_array().ok_or_else(|| {
        "qemu-img backing-chain output had an unexpected JSON structure".to_owned()
    })?;

    Ok(layers
        .iter()
        .filter_map(|layer| {
            Some(BackingChainLayer {
                filename: layer.get("filename")?.as_str()?.to_owned(),
                format: layer
                    .get("format")
                    .and_then(serde_json::Value::as_str)
                    .map(str::to_owned),
                virtual_size: layer
                    .get("virtual-size")
                    .and_then(serde_json::Value::as_u64),
                allocated_size: layer.get("actual-size").and_then(serde_json::Value::as_u64),
                backing_file: layer
                    .get("backing-filename")
                    .and_then(serde_json::Value::as_str)
                    .map(str::to_owned),
                backing_format: layer
                    .get("backing-filename-format")
                    .and_then(serde_json::Value::as_str)
                    .map(str::to_owned),
            })
        })
        .collect())
}

fn analyze_internal_snapshots(snapshots: &[InternalSnapshot]) -> Vec<String> {
    let mut anomalies = Vec::new();
    let mut seen_ids = HashSet::new();

    for (index, snapshot) in snapshots.iter().enumerate() {
        let label = if snapshot.name.is_empty() {
            format!("snapshot at index {}", index + 1)
        } else {
            format!("snapshot '{}' (ID {})", snapshot.name, snapshot.id)
        };

        if snapshot.id.trim().is_empty() {
            anomalies.push(format!("Internal {label} has no ID"));
        } else if !seen_ids.insert(snapshot.id.clone()) {
            anomalies.push(format!(
                "Duplicate internal snapshot ID '{}' found in {label}",
                snapshot.id
            ));
        }

        if snapshot.name.trim().is_empty() {
            anomalies.push(format!("Internal {label} has no name"));
        }

        if snapshot
            .date_nsec
            .is_some_and(|value| value >= 1_000_000_000)
        {
            anomalies.push(format!(
                "Internal {label} has an invalid date nanosecond value"
            ));
        }
        if snapshot
            .vm_clock_nsec
            .is_some_and(|value| value >= 1_000_000_000)
        {
            anomalies.push(format!(
                "Internal {label} has an invalid VM-clock nanosecond value"
            ));
        }
    }

    anomalies
}

fn analyze_backing_chain(chain: &[BackingChainLayer]) -> Vec<String> {
    let mut anomalies = Vec::new();
    let mut seen = HashSet::new();

    for (index, layer) in chain.iter().enumerate() {
        let layer_path = PathBuf::from(&layer.filename);
        if let Ok(resolved) = fs::canonicalize(&layer_path) {
            if !seen.insert(resolved) {
                anomalies.push(format!(
                    "Circular backing-chain reference detected at {}",
                    layer.filename
                ));
            }
        }

        if layer.format.is_none() {
            anomalies.push(format!(
                "Format metadata is unavailable for backing-chain layer {}",
                layer.filename
            ));
        }
        if layer.virtual_size.is_none() {
            anomalies.push(format!(
                "Virtual-size metadata is unavailable for backing-chain layer {}",
                layer.filename
            ));
        }

        let Some(backing_file) = &layer.backing_file else {
            continue;
        };
        let backing_path = PathBuf::from(backing_file);
        let resolved_backing = if backing_path.is_absolute() {
            backing_path
        } else {
            layer_path
                .parent()
                .unwrap_or_else(|| Path::new("."))
                .join(backing_path)
        };

        if !resolved_backing.exists() {
            anomalies.push(format!(
                "Missing backing file referenced by {}: {}",
                layer.filename,
                resolved_backing.display()
            ));
            continue;
        }

        let Some(next_layer) = chain.get(index + 1) else {
            anomalies.push(format!(
                "Backing reference from {} has no corresponding layer in QEMU's reported chain",
                layer.filename
            ));
            continue;
        };

        if let (Ok(expected), Ok(actual)) = (
            fs::canonicalize(&resolved_backing),
            fs::canonicalize(&next_layer.filename),
        ) {
            if expected != actual {
                anomalies.push(format!(
                    "Backing reference from {} does not match the next reported layer ({})",
                    layer.filename, next_layer.filename
                ));
            }
        }

        match (&layer.backing_format, &next_layer.format) {
            (Some(expected_format), Some(actual_format)) => {
                if !expected_format.eq_ignore_ascii_case(actual_format) {
                    anomalies.push(format!(
                        "Backing format mismatch for {}: declared {}, detected {}",
                        layer.filename, expected_format, actual_format
                    ));
                }
            }
            (Some(expected_format), None) => anomalies.push(format!(
                "Backing format {} is declared by {}, but the next layer's detected format is unavailable",
                expected_format, layer.filename
            )),
            (None, _) => anomalies.push(format!(
                "Declared backing format is unavailable for {}",
                layer.filename
            )),
        }

        match (layer.virtual_size, next_layer.virtual_size) {
            (Some(overlay_size), Some(backing_size)) if overlay_size != backing_size => {
                let relationship = if backing_size < overlay_size {
                    "smaller than"
                } else {
                    "different from"
                };
                anomalies.push(format!(
                    "Virtual-size mismatch: backing layer {} is {} its overlay {} ({} vs {} bytes); review required",
                    next_layer.filename,
                    relationship,
                    layer.filename,
                    backing_size,
                    overlay_size
                ));
            }
            (Some(_), None) => anomalies.push(format!(
                "Virtual size of backing layer {} is unavailable for comparison with {}",
                next_layer.filename, layer.filename
            )),
            (None, Some(_)) => anomalies.push(format!(
                "Virtual size of overlay {} is unavailable for comparison with backing layer {}",
                layer.filename, next_layer.filename
            )),
            _ => {}
        }
    }

    anomalies
}

fn inspect_consistency(path: &Path) -> Result<ImageConsistencyCheck, String> {
    // Deliberately omit -r/--repair: this command must never modify the image.
    let output = Command::new("qemu-img")
        .arg("check")
        .arg("--output=json")
        .arg(path)
        .output()
        .map_err(|error| format!("could not start qemu-img check: {error}"))?;

    let exit_code = output.status.code().unwrap_or(-1);
    if !matches!(exit_code, 0 | 2 | 3) {
        return Err(match exit_code {
            63 => "qemu-img check does not support this image format".to_owned(),
            1 => "qemu-img check could not complete because of an internal error".to_owned(),
            _ => format!("qemu-img check failed with exit code {exit_code}"),
        });
    }

    let metadata: serde_json::Value = serde_json::from_slice(&output.stdout)
        .map_err(|error| format!("qemu-img check returned invalid JSON: {error}"))?;
    let mut check = parse_consistency_check(&metadata, exit_code)?;
    check.diagnostics = parse_consistency_diagnostics(&String::from_utf8_lossy(&output.stderr));
    Ok(check)
}

fn parse_consistency_check(
    metadata: &serde_json::Value,
    exit_code: i32,
) -> Result<ImageConsistencyCheck, String> {
    let object = metadata
        .as_object()
        .ok_or_else(|| "qemu-img check returned an unexpected JSON structure".to_owned())?;
    let number = |key: &str| object.get(key).and_then(serde_json::Value::as_u64);

    Ok(ImageConsistencyCheck {
        exit_code,
        image_end_offset: number("image-end-offset"),
        total_clusters: number("total-clusters"),
        allocated_clusters: number("allocated-clusters"),
        fragmented_clusters: number("fragmented-clusters"),
        compressed_clusters: number("compressed-clusters"),
        check_errors: number("check-errors"),
        corruptions: number("corruptions"),
        leaks: number("leaks"),
        diagnostics: Vec::new(),
    })
}

fn parse_consistency_diagnostics(stderr: &str) -> Vec<ConsistencyDiagnostic> {
    let mut grouped: HashMap<String, ConsistencyDiagnostic> = HashMap::new();
    for line in stderr
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
    {
        if !line.starts_with("ERROR") && !line.starts_with("WARNING") {
            continue;
        }
        let category = line
            .split_once(':')
            .map(|(category, _)| category.trim())
            .unwrap_or(line);
        let diagnostic =
            grouped
                .entry(category.to_owned())
                .or_insert_with(|| ConsistencyDiagnostic {
                    category: category.to_owned(),
                    count: 0,
                    example: line.to_owned(),
                });
        diagnostic.count = diagnostic.count.saturating_add(1);
    }
    let mut diagnostics: Vec<_> = grouped.into_values().collect();
    diagnostics.sort_by(|left, right| {
        right
            .count
            .cmp(&left.count)
            .then_with(|| left.category.cmp(&right.category))
    });
    diagnostics
}

fn inspect_space_map(path: &Path) -> Result<SpaceAnalysis, String> {
    let output = Command::new("qemu-img")
        .arg("map")
        .arg("--output=json")
        .arg(path)
        .output()
        .map_err(|error| format!("could not start qemu-img map: {error}"))?;

    if !output.status.success() {
        return Err("qemu-img map could not read the allocation map".to_owned());
    }

    let map: serde_json::Value = serde_json::from_slice(&output.stdout)
        .map_err(|error| format!("qemu-img map returned invalid JSON: {error}"))?;
    parse_space_map(&map)
}

fn parse_space_map(map: &serde_json::Value) -> Result<SpaceAnalysis, String> {
    let extents = map
        .as_array()
        .ok_or_else(|| "qemu-img map returned an unexpected JSON structure".to_owned())?;

    let mut analysis = SpaceAnalysis::default();
    for extent in extents {
        let is_data = extent.get("data").and_then(serde_json::Value::as_bool);
        let is_zero = extent.get("zero").and_then(serde_json::Value::as_bool);
        let depth = extent.get("depth").and_then(serde_json::Value::as_u64);
        let offset = extent.get("offset").and_then(serde_json::Value::as_u64);
        let Some(length) = extent.get("length").and_then(serde_json::Value::as_u64) else {
            continue;
        };

        if is_data == Some(true) {
            analysis.data_bytes = analysis.data_bytes.saturating_add(length);
            analysis.data_extents = analysis.data_extents.saturating_add(1);
        }

        if is_zero == Some(true) {
            analysis.zero_bytes = analysis.zero_bytes.saturating_add(length);
            analysis.zero_extents = analysis.zero_extents.saturating_add(1);
        }

        // Count only explicit top-level holes: QEMU reports no data, does not
        // know the range to be zero, no backing-chain depth, and no host offset.
        // Missing map fields are deliberately not interpreted as unallocated.
        if is_data == Some(false) && is_zero == Some(false) && depth == Some(0) && offset.is_none()
        {
            analysis.unallocated_bytes = analysis.unallocated_bytes.saturating_add(length);
            analysis.unallocated_extents = analysis.unallocated_extents.saturating_add(1);
        }

        if depth.is_some_and(|value| value > 0) {
            analysis.backing_chain_bytes = analysis.backing_chain_bytes.saturating_add(length);
            analysis.backing_chain_extents = analysis.backing_chain_extents.saturating_add(1);
        }

        // A data=false extent with a host offset is preallocated in the image.
        // This is a review indicator, not a prediction of reclaimable host space.
        if is_data == Some(false) && offset.is_some() {
            analysis.preallocated_bytes = analysis.preallocated_bytes.saturating_add(length);
            analysis.preallocated_extents = analysis.preallocated_extents.saturating_add(1);
        }
    }

    Ok(analysis)
}
fn parse_image_details(metadata: &serde_json::Value, format: ImageFormat) -> ImageDetails {
    let object = metadata.as_object();
    let number = |key: &str| {
        object
            .and_then(|value| value.get(key))
            .and_then(serde_json::Value::as_u64)
    };
    let string = |key: &str| {
        object
            .and_then(|value| value.get(key))
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned)
    };

    let snapshots = if format == ImageFormat::Qcow2 {
        metadata
            .get("snapshots")
            .and_then(serde_json::Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .map(|item| InternalSnapshot {
                        id: item
                            .get("id")
                            .and_then(serde_json::Value::as_str)
                            .unwrap_or_default()
                            .to_owned(),
                        name: item
                            .get("name")
                            .and_then(serde_json::Value::as_str)
                            .unwrap_or_default()
                            .to_owned(),
                        vm_state_size: item
                            .get("vm-state-size")
                            .and_then(serde_json::Value::as_u64),
                        date_sec: item.get("date-sec").and_then(serde_json::Value::as_i64),
                        date_nsec: item.get("date-nsec").and_then(serde_json::Value::as_u64),
                        vm_clock_sec: item.get("vm-clock-sec").and_then(serde_json::Value::as_u64),
                        vm_clock_nsec: item
                            .get("vm-clock-nsec")
                            .and_then(serde_json::Value::as_u64),
                    })
                    .collect()
            })
    } else {
        None
    };

    let format_data = metadata
        .get("format-specific")
        .and_then(|value| value.get("data"));

    let vmdk = if format == ImageFormat::Vmdk {
        format_data.map(|data| VmdkDetails {
            create_type: data
                .get("create-type")
                .and_then(serde_json::Value::as_str)
                .map(str::to_owned),
        })
    } else {
        None
    };

    let qcow2 = if format == ImageFormat::Qcow2 {
        format_data.map(|data| Qcow2Details {
            compatibility: data
                .get("compat")
                .and_then(serde_json::Value::as_str)
                .map(str::to_owned),
            compression_type: data
                .get("compression-type")
                .and_then(serde_json::Value::as_str)
                .map(str::to_owned),
            lazy_refcounts: data
                .get("lazy-refcounts")
                .and_then(serde_json::Value::as_bool),
            refcount_bits: data
                .get("refcount-bits")
                .and_then(serde_json::Value::as_u64),
            corrupt: data.get("corrupt").and_then(serde_json::Value::as_bool),
            extended_l2: data.get("extended-l2").and_then(serde_json::Value::as_bool),
        })
    } else {
        None
    };

    ImageDetails {
        virtual_size: number("virtual-size"),
        allocated_size: number("actual-size"),
        backing_file: string("backing-filename"),
        qcow2,
        vmdk,
        snapshots,
        snapshot_anomalies: Vec::new(),
        consistency_check: None,
        consistency_check_issue: None,
        backing_chain: None,
        backing_chain_issue: None,
        backing_chain_anomalies: Vec::new(),
        space_analysis: None,
        space_analysis_issue: None,
    }
}

fn discover_images_with_inspector<F>(
    roots: &[PathBuf],
    max_depth: usize,
    mut inspector: F,
) -> DiscoveryReport
where
    F: FnMut(&Path) -> Result<Option<(ImageFormat, ImageDetails)>, String>,
{
    let mut report = DiscoveryReport::default();
    let mut seen = HashSet::new();

    for root in roots {
        scan_path(root, 0, max_depth, &mut seen, &mut inspector, &mut report);
    }

    report
        .candidates
        .sort_by(|left, right| left.path.cmp(&right.path));
    report
        .issues
        .sort_by(|left, right| left.path.cmp(&right.path));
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
    F: FnMut(&Path) -> Result<Option<(ImageFormat, ImageDetails)>, String>,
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
                Ok(Some((format, details))) => report.candidates.push(ImageCandidate {
                    path: path.to_path_buf(),
                    format,
                    file_size: metadata.len(),
                    details,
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
    use super::{ImageFormat, discover_images_with_inspector};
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
    fn parses_qemu_consistency_check_results() {
        let metadata = serde_json::json!({
            "image-end-offset": 1048576_u64,
            "total-clusters": 256_u64,
            "allocated-clusters": 128_u64,
            "fragmented-clusters": 4_u64,
            "compressed-clusters": 2_u64,
            "check-errors": 0_u64,
            "corruptions": 0_u64,
            "leaks": 0_u64
        });
        let check =
            super::parse_consistency_check(&metadata, 0).expect("parse consistent image check");
        assert_eq!(check.exit_code, 0);
        assert_eq!(check.total_clusters, Some(256));
        assert_eq!(check.allocated_clusters, Some(128));
        assert_eq!(check.fragmented_clusters, Some(4));
        assert_eq!(check.corruptions, Some(0));
        assert_eq!(check.leaks, Some(0));

        let corrupt =
            super::parse_consistency_check(&metadata, 2).expect("parse corrupt image check");
        assert_eq!(corrupt.exit_code, 2);
    }

    #[test]
    fn groups_repeated_qemu_consistency_diagnostics() {
        let stderr = "ERROR OFLAG_COPIED data cluster: l2_entry=1000 refcount=0\nERROR OFLAG_COPIED data cluster: l2_entry=2000 refcount=0\nWARNING another issue\n";
        let diagnostics = super::parse_consistency_diagnostics(stderr);
        assert_eq!(diagnostics.len(), 2);
        assert_eq!(diagnostics[0].category, "ERROR OFLAG_COPIED data cluster");
        assert_eq!(diagnostics[0].count, 2);
        assert!(diagnostics[0].example.contains("l2_entry=1000"));
        assert_eq!(diagnostics[1].category, "WARNING another issue");
        assert_eq!(diagnostics[1].count, 1);
    }

    #[test]
    fn rejects_invalid_consistency_check_json_shape() {
        let metadata = serde_json::json!([{"total-clusters": 1}]);
        assert!(super::parse_consistency_check(&metadata, 0).is_err());
    }

    #[test]
    fn parses_qemu_metadata_and_qcow2_features() {
        let metadata: serde_json::Value = serde_json::json!({
            "virtual-size": 32212254720_u64, "actual-size": 8589934592_u64,
            "backing-filename": "base.qcow2",
            "format-specific": {"type": "qcow2", "data": {
                "compat": "1.1", "compression-type": "zlib", "lazy-refcounts": true,
                "refcount-bits": 16, "corrupt": false, "extended-l2": false
            }}
        });
        let details = super::parse_image_details(&metadata, ImageFormat::Qcow2);
        assert_eq!(details.virtual_size, Some(32212254720));
        assert_eq!(details.allocated_size, Some(8589934592));
        assert_eq!(details.backing_file.as_deref(), Some("base.qcow2"));
        let qcow2 = details.qcow2.expect("QCOW2 details");
        assert_eq!(qcow2.compatibility.as_deref(), Some("1.1"));
        assert_eq!(qcow2.compression_type.as_deref(), Some("zlib"));
        assert_eq!(qcow2.lazy_refcounts, Some(true));
        assert_eq!(qcow2.refcount_bits, Some(16));
        assert_eq!(qcow2.corrupt, Some(false));
    }

    #[test]
    fn parses_vmdk_create_type_for_compression_assessment() {
        let metadata = serde_json::json!({
            "format-specific": {
                "type": "vmdk",
                "data": { "create-type": "streamOptimized" }
            }
        });
        let details = super::parse_image_details(&metadata, ImageFormat::Vmdk);
        assert_eq!(
            details.vmdk.and_then(|vmdk| vmdk.create_type).as_deref(),
            Some("streamOptimized")
        );
    }

    #[test]
    fn parses_qemu_backing_chain_layers() {
        let metadata = serde_json::json!([
            {
                "filename": "/images/overlay.qcow2",
                "format": "qcow2",
                "virtual-size": 1073741824_u64,
                "actual-size": 536870912_u64,
                "backing-filename": "base.qcow2",
                "backing-filename-format": "qcow2"
            },
            {
                "filename": "/images/base.qcow2",
                "format": "qcow2",
                "virtual-size": 1073741824_u64,
                "actual-size": 268435456_u64
            }
        ]);

        let chain = super::parse_backing_chain(&metadata).expect("parse backing chain");
        assert_eq!(chain.len(), 2);
        assert_eq!(chain[0].filename, "/images/overlay.qcow2");
        assert_eq!(chain[0].format.as_deref(), Some("qcow2"));
        assert_eq!(chain[0].virtual_size, Some(1073741824));
        assert_eq!(chain[0].allocated_size, Some(536870912));
        assert_eq!(chain[0].backing_file.as_deref(), Some("base.qcow2"));
        assert_eq!(chain[0].backing_format.as_deref(), Some("qcow2"));
        assert_eq!(chain[1].filename, "/images/base.qcow2");
        assert_eq!(chain[1].backing_file, None);
    }

    #[test]
    fn detects_missing_backing_file_and_format_mismatch() {
        let temp = TestDirectory::new();
        let overlay = temp.path().join("overlay.qcow2");
        let base = temp.path().join("base.qcow2");
        fs::write(&overlay, b"overlay").expect("write overlay");
        fs::write(&base, b"base").expect("write base");

        let chain = vec![
            super::BackingChainLayer {
                filename: overlay.display().to_string(),
                backing_file: Some("base.qcow2".to_owned()),
                backing_format: Some("vmdk".to_owned()),
                ..Default::default()
            },
            super::BackingChainLayer {
                filename: base.display().to_string(),
                format: Some("qcow2".to_owned()),
                ..Default::default()
            },
        ];
        let anomalies = super::analyze_backing_chain(&chain);
        assert!(
            anomalies
                .iter()
                .any(|item| item.contains("Backing format mismatch"))
        );

        let missing_chain = vec![super::BackingChainLayer {
            filename: overlay.display().to_string(),
            backing_file: Some("missing.qcow2".to_owned()),
            ..Default::default()
        }];
        let anomalies = super::analyze_backing_chain(&missing_chain);
        assert!(
            anomalies
                .iter()
                .any(|item| item.contains("Missing backing file"))
        );
    }

    #[test]
    fn detects_backing_chain_virtual_size_and_missing_metadata() {
        let temp = TestDirectory::new();
        let overlay = temp.path().join("overlay.qcow2");
        let base = temp.path().join("base.qcow2");
        fs::write(&overlay, b"overlay").expect("write overlay");
        fs::write(&base, b"base").expect("write base");

        let chain = vec![
            super::BackingChainLayer {
                filename: overlay.display().to_string(),
                format: Some("qcow2".to_owned()),
                virtual_size: Some(2_048),
                backing_file: Some("base.qcow2".to_owned()),
                backing_format: Some("qcow2".to_owned()),
                ..Default::default()
            },
            super::BackingChainLayer {
                filename: base.display().to_string(),
                format: Some("qcow2".to_owned()),
                virtual_size: Some(1_024),
                ..Default::default()
            },
        ];
        let anomalies = super::analyze_backing_chain(&chain);
        assert!(
            anomalies
                .iter()
                .any(|item| item.contains("Virtual-size mismatch"))
        );
        assert!(anomalies.iter().any(|item| item.contains("smaller than")));

        let incomplete = vec![
            super::BackingChainLayer {
                filename: overlay.display().to_string(),
                backing_file: Some("base.qcow2".to_owned()),
                ..Default::default()
            },
            super::BackingChainLayer {
                filename: base.display().to_string(),
                ..Default::default()
            },
        ];
        let anomalies = super::analyze_backing_chain(&incomplete);
        assert!(
            anomalies
                .iter()
                .any(|item| item.contains("Format metadata is unavailable"))
        );
        assert!(
            anomalies
                .iter()
                .any(|item| item.contains("Virtual-size metadata is unavailable"))
        );
        assert!(
            anomalies
                .iter()
                .any(|item| item.contains("Declared backing format is unavailable"))
        );
    }

    #[test]
    fn detects_circular_backing_chain_paths() {
        let temp = TestDirectory::new();
        let image = temp.path().join("same.qcow2");
        fs::write(&image, b"image").expect("write image");
        let chain = vec![
            super::BackingChainLayer {
                filename: image.display().to_string(),
                ..Default::default()
            },
            super::BackingChainLayer {
                filename: image.display().to_string(),
                ..Default::default()
            },
        ];
        let anomalies = super::analyze_backing_chain(&chain);
        assert!(anomalies.iter().any(|item| item.contains("Circular")));
    }

    #[test]
    fn parses_internal_qcow2_snapshot_metadata() {
        let metadata = serde_json::json!({
            "format": "qcow2",
            "snapshots": [{
                "id": "3",
                "name": "before-upgrade",
                "vm-state-size": 1048576_u64,
                "date-sec": 1735689600_i64,
                "date-nsec": 125000000_u64,
                "vm-clock-sec": 3600_u64,
                "vm-clock-nsec": 500_u64
            }]
        });

        let details = super::parse_image_details(&metadata, ImageFormat::Qcow2);
        let snapshots = details.snapshots.expect("snapshot list");
        assert_eq!(snapshots.len(), 1);
        assert_eq!(snapshots[0].id, "3");
        assert_eq!(snapshots[0].name, "before-upgrade");
        assert_eq!(snapshots[0].vm_state_size, Some(1048576));
        assert_eq!(snapshots[0].date_sec, Some(1735689600));
        assert_eq!(snapshots[0].date_nsec, Some(125000000));
        assert_eq!(snapshots[0].vm_clock_sec, Some(3600));
        assert_eq!(snapshots[0].vm_clock_nsec, Some(500));
    }

    #[test]
    fn detects_internal_snapshot_metadata_anomalies() {
        let snapshots = vec![
            super::InternalSnapshot {
                id: "7".to_owned(),
                name: "before-upgrade".to_owned(),
                date_nsec: Some(1_000_000_000),
                vm_clock_nsec: Some(1_000_000_001),
                ..Default::default()
            },
            super::InternalSnapshot {
                id: "7".to_owned(),
                name: String::new(),
                ..Default::default()
            },
        ];

        let anomalies = super::analyze_internal_snapshots(&snapshots);
        assert!(
            anomalies
                .iter()
                .any(|item| item.contains("Duplicate internal snapshot ID"))
        );
        assert!(anomalies.iter().any(|item| item.contains("has no name")));
        assert!(
            anomalies
                .iter()
                .any(|item| item.contains("invalid date nanosecond"))
        );
        assert!(
            anomalies
                .iter()
                .any(|item| item.contains("invalid VM-clock nanosecond"))
        );
    }

    #[test]
    fn preserves_internal_snapshots_with_missing_id_or_name() {
        let metadata = serde_json::json!({
            "snapshots": [{"id": "1"}, {"name": "unnamed-id"}]
        });
        let details = super::parse_image_details(&metadata, ImageFormat::Qcow2);
        let snapshots = details.snapshots.expect("snapshot list");
        assert_eq!(snapshots.len(), 2);
        assert_eq!(snapshots[0].name, "");
        assert_eq!(snapshots[1].id, "");
    }

    #[test]
    fn parses_qemu_map_preallocated_extents() {
        let map = serde_json::json!([
            {"start": 0, "length": 4096, "data": false, "zero": true, "offset": 8192},
            {"start": 4096, "length": 8192, "data": false, "zero": true},
            {"start": 12288, "length": 4096, "data": true, "zero": false, "offset": 16384}
        ]);

        let analysis = super::parse_space_map(&map).expect("parse allocation map");
        assert_eq!(analysis.preallocated_bytes, 4096);
        assert_eq!(analysis.preallocated_extents, 1);
    }

    #[test]
    fn classifies_data_zero_and_backing_chain_extents() {
        let map = serde_json::json!([
            {"start": 0, "length": 4096, "data": true, "zero": false, "depth": 0, "offset": 8192},
            {"start": 4096, "length": 8192, "data": false, "zero": true, "depth": 0},
            {"start": 12288, "length": 2048, "data": true, "zero": false, "depth": 1, "offset": 16384},
            {"start": 14336, "length": 1024, "data": false, "zero": true, "depth": 1, "offset": 18432},
            {"start": 15360, "length": 4096, "data": false, "zero": false, "depth": 0},
            {"start": 19456, "data": true, "zero": false, "depth": 0}
        ]);

        let analysis = super::parse_space_map(&map).expect("parse allocation map");
        assert_eq!(analysis.data_bytes, 6144);
        assert_eq!(analysis.data_extents, 2);
        assert_eq!(analysis.zero_bytes, 9216);
        assert_eq!(analysis.zero_extents, 2);
        assert_eq!(analysis.unallocated_bytes, 4096);
        assert_eq!(analysis.unallocated_extents, 1);
        assert_eq!(analysis.backing_chain_bytes, 3072);
        assert_eq!(analysis.backing_chain_extents, 2);
        assert_eq!(analysis.preallocated_bytes, 1024);
        assert_eq!(analysis.preallocated_extents, 1);
    }

    #[test]
    fn maps_qemu_formats() {
        assert_eq!(
            ImageFormat::from_qemu_format("qcow2"),
            Some(ImageFormat::Qcow2)
        );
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

        let report = discover_images_with_inspector(&[temp.path().to_path_buf()], 4, |path| {
            if path == extensionless || path == backup {
                Ok(Some((ImageFormat::Qcow2, super::ImageDetails::default())))
            } else {
                Ok(None)
            }
        });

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
        let report =
            discover_images_with_inspector(std::slice::from_ref(&missing), 2, |_| Ok(None));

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

        let report = discover_images_with_inspector(&[temp.path().to_path_buf()], 1, |_| {
            Ok(Some((ImageFormat::Qcow2, super::ImageDetails::default())))
        });

        assert_eq!(report.candidates.len(), 2);
        assert!(
            report
                .candidates
                .iter()
                .all(|item| !item.path.ends_with("two.qcow2"))
        );
    }
}
