//! Transactional in-place compression of supported virtual disk images.
//!
//! Conversion is performed into a temporary sibling directory. The result is
//! verified against the source before the source is moved to a backup (or a
//! temporary rollback location) and the converted image is installed.

use super::compression::{
    CompressionEstimate, ImageFingerprint, SupportLevel, current_format_compression,
    estimate_current_format_compression,
};
use super::discovery::{ImageDetails, ImageFormat};
use std::ffi::OsString;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{DirBuilderExt, MetadataExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

static TEMP_SEQUENCE: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone)]
pub struct CompressionRunResult {
    pub original_bytes: u64,
    pub compressed_bytes: u64,
    pub actual_savings_percent: f64,
    pub estimated_deflate_savings_percent: Option<f64>,
    pub backup_path: Option<PathBuf>,
    pub algorithm: &'static str,
    pub technical_details: Vec<String>,
    pub stage_timings: Vec<String>,
}

impl CompressionRunResult {
    pub fn savings_bytes(&self) -> i128 {
        self.original_bytes as i128 - self.compressed_bytes as i128
    }
}

/// Compress an image in place, preserving the original in an incremented .bak
/// file when requested.
///
/// The conversion is refused for images with backing files or internal
/// snapshots because a plain qemu-img convert would change their structure.
pub fn compress_image_in_place(
    path: &Path,
    format: ImageFormat,
    details: &ImageDetails,
    keep_backup: bool,
) -> Result<CompressionRunResult, String> {
    compress_image_in_place_with_cached_estimate(path, format, details, keep_backup, None)
}

/// Reuse an estimate only when its filesystem fingerprint still matches the source.
pub fn compress_image_in_place_with_cached_estimate(
    path: &Path,
    format: ImageFormat,
    details: &ImageDetails,
    keep_backup: bool,
    cached_estimate: Option<(ImageFingerprint, CompressionEstimate)>,
) -> Result<CompressionRunResult, String> {
    compress_image_in_place_with_operations_and_estimate(
        path,
        format,
        details,
        keep_backup,
        &|args| Command::new("qemu-img").args(args).output(),
        &|source, size, permissions| create_backup_copy(source, size, permissions),
        &|source, destination| fs::rename(source, destination),
        cached_estimate,
    )
}

type QemuExecutor = dyn Fn(&[OsString]) -> io::Result<Output>;

#[cfg(test)]
fn compress_image_in_place_with_executor(
    path: &Path,
    format: ImageFormat,
    details: &ImageDetails,
    keep_backup: bool,
    execute: &QemuExecutor,
) -> Result<CompressionRunResult, String> {
    compress_image_in_place_with_operations(
        path,
        format,
        details,
        keep_backup,
        execute,
        &|source, size, permissions| create_backup_copy(source, size, permissions),
        &|source, destination| fs::rename(source, destination),
    )
}

type BackupCreator = dyn Fn(&Path, u64, fs::Permissions) -> Result<PathBuf, String>;
type FileRenamer = dyn Fn(&Path, &Path) -> io::Result<()>;

#[cfg(test)]
fn compress_image_in_place_with_operations(
    path: &Path,
    format: ImageFormat,
    details: &ImageDetails,
    keep_backup: bool,
    execute: &QemuExecutor,
    create_backup: &BackupCreator,
    rename_file: &FileRenamer,
) -> Result<CompressionRunResult, String> {
    compress_image_in_place_with_operations_and_estimate(
        path,
        format,
        details,
        keep_backup,
        execute,
        create_backup,
        rename_file,
        None,
    )
}

#[allow(clippy::too_many_arguments)]
fn compress_image_in_place_with_operations_and_estimate(
    path: &Path,
    format: ImageFormat,
    details: &ImageDetails,
    keep_backup: bool,
    execute: &QemuExecutor,
    create_backup: &BackupCreator,
    rename_file: &FileRenamer,
    cached_estimate: Option<(ImageFingerprint, CompressionEstimate)>,
) -> Result<CompressionRunResult, String> {
    let diagnostic_started = Instant::now();
    let mut stage_timings = Vec::new();
    let methods = current_format_compression(format, details);
    if !methods
        .iter()
        .any(|method| method.support == SupportLevel::Supported)
    {
        return Err(
            "Compression is not confirmed as supported for this image format/subformat.".to_owned(),
        );
    }

    let source_metadata = fs::symlink_metadata(path)
        .map_err(|error| format!("Could not inspect source image: {error}"))?;
    if !source_metadata.file_type().is_file() {
        return Err("The selected path is no longer a regular file.".to_owned());
    }
    ensure_single_link(&source_metadata)?;
    let original_bytes = source_metadata.len();
    let original_modified = source_metadata.modified().ok();
    let mut technical_details = vec![
        format!("Source path: {}", path.display()),
        format!("Source format requested: {}", qemu_format_name(format)),
        format!("Source physical size: {original_bytes} bytes"),
        format!("Backup requested: {keep_backup}"),
        "Source opened as a regular file; single-link validation passed".to_owned(),
    ];
    let cached_estimate = cached_estimate.filter(|(fingerprint, _)| {
        fingerprint == &ImageFingerprint::from_metadata(&source_metadata)
    });

    ensure_image_not_in_use(path, None)?;

    let info = read_image_info(path, execute)?;
    stage_timings.push(format!(
        "Initial inspection: {:.2} s",
        diagnostic_started.elapsed().as_secs_f64()
    ));
    let info_format = info
        .get("format")
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| "QEMU did not report the source image format.".to_owned())?;
    technical_details.push(format!("QEMU detected source format: {info_format}"));
    if let Some(size) = info.get("virtual-size").and_then(serde_json::Value::as_u64) {
        technical_details.push(format!("Source virtual capacity: {size} bytes"));
    }
    if let Some(size) = info.get("actual-size").and_then(serde_json::Value::as_u64) {
        technical_details.push(format!("QEMU reported allocated size: {size} bytes"));
    }
    if let Some(cluster_size) = info.get("cluster-size").and_then(serde_json::Value::as_u64) {
        technical_details.push(format!("QCOW cluster size: {cluster_size} bytes"));
    }
    if let Some(backing) = info
        .get("backing-filename")
        .and_then(serde_json::Value::as_str)
    {
        technical_details.push(format!("Backing file: {backing}"));
    }
    if let Some(snapshots) = info.get("snapshots").and_then(serde_json::Value::as_array) {
        technical_details.push(format!("Internal snapshot count: {}", snapshots.len()));
    }
    if let Some(data) = info
        .get("format-specific")
        .and_then(|value| value.get("data"))
    {
        for key in [
            "compat",
            "compression-type",
            "lazy-refcounts",
            "refcount-bits",
            "extended-l2",
            "create-type",
        ] {
            if let Some(value) = data.get(key) {
                technical_details.push(format!("Source {key}: {value}"));
            }
        }
    }
    if !info_format.eq_ignore_ascii_case(qemu_format_name(format)) {
        return Err(
            "The image format changed since it was analyzed. Analyze images again.".to_owned(),
        );
    }
    if info
        .get("backing-filename")
        .and_then(serde_json::Value::as_str)
        .is_some_and(|value| !value.is_empty())
    {
        return Err("This image uses a backing file. Compression is blocked to avoid changing its image chain.".to_owned());
    }
    if info
        .get("snapshots")
        .and_then(serde_json::Value::as_array)
        .is_some_and(|snapshots| !snapshots.is_empty())
    {
        return Err("This image contains internal snapshots. Compression is blocked because a standard conversion would not preserve them.".to_owned());
    }

    let source_check_started = Instant::now();
    if format == ImageFormat::Qcow2 {
        let check = execute(&[
            "check".into(),
            "--output=json".into(),
            path.as_os_str().to_owned(),
        ])
        .map_err(|error| format!("Could not start qemu-img check: {error}"))?;
        if !check.status.success() {
            return Err(format!(
                "The source QCOW2 image did not pass its consistency check; compression was cancelled. {}",
                String::from_utf8_lossy(&check.stderr).trim()
            ));
        }
    }

    if format == ImageFormat::Qcow2 {
        technical_details.push("Source QCOW2 consistency check: passed".to_owned());
        stage_timings.push(format!(
            "Source consistency check: {:.2} s",
            source_check_started.elapsed().as_secs_f64()
        ));
    }

    let estimate_started = Instant::now();
    let estimate_was_cached = cached_estimate.is_some();
    let estimate_result = match cached_estimate {
        Some((_, estimate)) => Ok(estimate),
        None => estimate_current_format_compression(path, format, details),
    };
    let estimated_deflate_savings_percent = match estimate_result {
        Ok(estimate) => {
            if estimate_was_cached {
                stage_timings
                    .push("Cached compression estimate reused; analysis skipped".to_owned());
            } else {
                stage_timings.extend(
                    estimate
                        .stage_timings
                        .iter()
                        .map(|timing| format!("Estimate — {timing}")),
                );
            }
            technical_details.push(format!(
                "Estimated final file size (zlib/DEFLATE): {} bytes",
                estimate.deflate.estimated_final_file_bytes
            ));
            technical_details.push(format!(
                "Estimated savings (zlib/DEFLATE): {:.2}%",
                estimate.deflate.estimated_savings_percent
            ));
            technical_details.push(format!(
                "Estimator sampled {} data blocks of {} bytes",
                estimate.sample_count, estimate.sample_size
            ));
            technical_details.push(format!(
                "Logical data bytes included in estimate: {}",
                estimate.data_bytes
            ));
            technical_details.push(format!(
                "Preallocated unused bytes detected: {}",
                estimate.preallocated_bytes
            ));
            if let Some(zstd) = estimate.zstd.as_ref() {
                technical_details.push(format!(
                    "Estimated final file size (zstd): {} bytes",
                    zstd.estimated_final_file_bytes
                ));
                technical_details.push(format!(
                    "Estimated savings (zstd): {:.2}%",
                    zstd.estimated_savings_percent
                ));
            }
            Some(estimate.deflate.estimated_savings_percent)
        }
        Err(error) => {
            stage_timings.push(format!("Compression estimate unavailable: {error}"));
            None
        }
    };
    stage_timings.push(format!(
        "Compression estimate (including analysis): {:.2} s",
        estimate_started.elapsed().as_secs_f64()
    ));

    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let temp_dir = create_temp_directory(parent)?;
    let temp_output = temp_dir.join("compressed-image");
    let rollback_path = temp_dir.join("original-image");

    technical_details.push(format!("Temporary output path: {}", temp_output.display()));
    technical_details.push(format!(
        "QEMU conversion command: qemu-img convert{} -p -c -f {} -O {}{} {} {}",
        if format == ImageFormat::Qcow2 {
            " --bitmaps"
        } else {
            ""
        },
        qemu_format_name(format),
        qemu_format_name(format),
        match format {
            ImageFormat::Qcow2 => format!(
                " -o compat={},compression_type=zlib",
                details
                    .qcow2
                    .as_ref()
                    .and_then(|value| value.compatibility.as_deref())
                    .unwrap_or("1.1")
            ),
            ImageFormat::Vmdk => " -o subformat=streamOptimized".to_owned(),
            _ => String::new(),
        },
        path.display(),
        temp_output.display()
    ));
    let conversion_started = Instant::now();
    if let Err(error) = run_conversion(path, &temp_output, format, details, execute) {
        let _ = fs::remove_dir_all(&temp_dir);
        return Err(error);
    }
    technical_details.push("QEMU image conversion: completed successfully".to_owned());
    stage_timings.push(format!(
        "Conversion: {:.2} s",
        conversion_started.elapsed().as_secs_f64()
    ));
    let output_inspection_started = Instant::now();
    let output_info = match read_image_info(&temp_output, execute) {
        Ok(info) => info,
        Err(error) => {
            let _ = fs::remove_dir_all(&temp_dir);
            return Err(format!("Converted image could not be inspected: {error}"));
        }
    };
    let output_format = output_info
        .get("format")
        .and_then(serde_json::Value::as_str);
    if format == ImageFormat::Qcow2 && qcow2_bitmaps(&info) != qcow2_bitmaps(&output_info) {
        let _ = fs::remove_dir_all(&temp_dir);
        return Err("Persistent QCOW2 bitmap metadata was not preserved by conversion. The original was not changed.".to_owned());
    }
    let source_virtual_size = info.get("virtual-size").and_then(serde_json::Value::as_u64);
    let output_virtual_size = output_info
        .get("virtual-size")
        .and_then(serde_json::Value::as_u64);
    let output_format_data = output_info
        .get("format-specific")
        .and_then(|value| value.get("data"));
    let output_compression_is_valid = match format {
        ImageFormat::Qcow2 => {
            output_format_data
                .and_then(|data| data.get("compression-type"))
                .and_then(serde_json::Value::as_str)
                == Some("zlib")
        }
        ImageFormat::Vmdk => output_format_data
            .and_then(|data| data.get("create-type"))
            .and_then(serde_json::Value::as_str)
            .is_some_and(|value| value.eq_ignore_ascii_case("streamOptimized")),
        _ => true,
    };
    if output_format != Some(qemu_format_name(format))
        || source_virtual_size != output_virtual_size
        || !output_compression_is_valid
    {
        let _ = fs::remove_dir_all(&temp_dir);
        return Err("The converted image format, compression configuration, or virtual capacity does not match the requested output. The original was not changed.".to_owned());
    }

    stage_timings.push(format!(
        "Output metadata inspection: {:.2} s",
        output_inspection_started.elapsed().as_secs_f64()
    ));

    let comparison_started = Instant::now();
    let compare = execute(&[
        "compare".into(),
        "-f".into(),
        qemu_format_name(format).into(),
        "-F".into(),
        qemu_format_name(format).into(),
        path.as_os_str().to_owned(),
        temp_output.as_os_str().to_owned(),
    ])
    .map_err(|error| format!("Could not start qemu-img compare: {error}"));
    let compare = match compare {
        Ok(output) => output,
        Err(error) => {
            let _ = fs::remove_dir_all(&temp_dir);
            return Err(error);
        }
    };
    if !compare.status.success() {
        let _ = fs::remove_dir_all(&temp_dir);
        return Err(format!(
            "The converted image did not compare equal to the source. The original was not changed. {}",
            String::from_utf8_lossy(&compare.stderr).trim()
        ));
    }

    technical_details.push(
        "QEMU content comparison: passed; source and converted guest data are identical".to_owned(),
    );
    technical_details.push(format!(
        "QEMU comparison command: qemu-img compare -f {} -F {} {} {}",
        qemu_format_name(format),
        qemu_format_name(format),
        path.display(),
        temp_output.display()
    ));
    stage_timings.push(format!(
        "Content comparison: {:.2} s",
        comparison_started.elapsed().as_secs_f64()
    ));

    let output_check_started = Instant::now();
    if format == ImageFormat::Qcow2 {
        let check = execute(&[
            "check".into(),
            "--output=json".into(),
            temp_output.as_os_str().to_owned(),
        ])
        .map_err(|error| format!("Could not validate converted QCOW2 image: {error}"));
        let check = match check {
            Ok(output) => output,
            Err(error) => {
                let _ = fs::remove_dir_all(&temp_dir);
                return Err(error);
            }
        };
        if !check.status.success() {
            let _ = fs::remove_dir_all(&temp_dir);
            return Err(format!(
                "The converted QCOW2 image did not pass its consistency check. The original was not changed. {}",
                String::from_utf8_lossy(&check.stderr).trim()
            ));
        }
    }

    if format == ImageFormat::Qcow2 {
        technical_details.push("Converted QCOW2 consistency check: passed".to_owned());
        stage_timings.push(format!(
            "Output consistency check: {:.2} s",
            output_check_started.elapsed().as_secs_f64()
        ));
    }

    let current_metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) => {
            let _ = fs::remove_dir_all(&temp_dir);
            return Err(format!(
                "Could not recheck source image before replacement: {error}"
            ));
        }
    };
    if !current_metadata.file_type().is_file()
        || current_metadata.dev() != source_metadata.dev()
        || current_metadata.ino() != source_metadata.ino()
        || current_metadata.nlink() != source_metadata.nlink()
        || current_metadata.uid() != source_metadata.uid()
        || current_metadata.gid() != source_metadata.gid()
        || current_metadata.mode() != source_metadata.mode()
        || current_metadata.ctime() != source_metadata.ctime()
        || current_metadata.ctime_nsec() != source_metadata.ctime_nsec()
        || current_metadata.len() != original_bytes
        || (original_modified.is_some() && current_metadata.modified().ok() != original_modified)
    {
        let _ = fs::remove_dir_all(&temp_dir);
        return Err(
            "The source image changed during compression. The original was not replaced."
                .to_owned(),
        );
    }

    technical_details
        .push("Source identity and metadata recheck before replacement: passed".to_owned());
    if let Err(error) = copy_file_metadata(path, &temp_output) {
        let _ = fs::remove_dir_all(&temp_dir);
        return Err(format!(
            "Could not preserve source ownership, permissions, ACLs, or extended attributes: {error}"
        ));
    }

    if let Err(error) = File::open(&temp_output).and_then(|file| file.sync_all()) {
        let _ = fs::remove_dir_all(&temp_dir);
        return Err(format!(
            "Could not flush the converted image to disk before replacement: {error}"
        ));
    }
    let compressed_bytes = match fs::metadata(&temp_output) {
        Ok(metadata) => metadata.len(),
        Err(error) => {
            let _ = fs::remove_dir_all(&temp_dir);
            return Err(format!("Could not inspect converted image size: {error}"));
        }
    };

    // QEMU uses OFD byte-range locks on Linux. Holding an exclusive lock over
    // the complete source file prevents a cooperating QEMU/libvirt process
    // from opening it while the backup and atomic replacement are performed.
    let source_lock = match acquire_exclusive_image_lock(path) {
        Ok(lock) => lock,
        Err(error) => {
            let _ = fs::remove_dir_all(&temp_dir);
            return Err(error);
        }
    };
    if let Err(error) = ensure_image_not_in_use(path, Some(source_lock.as_raw_fd())) {
        let _ = fs::remove_dir_all(&temp_dir);
        return Err(error);
    }

    let backup_started = Instant::now();
    let backup_path = if keep_backup {
        match create_backup(path, original_bytes, source_metadata.permissions()) {
            Ok(path) => Some(path),
            Err(error) => {
                let _ = fs::remove_dir_all(&temp_dir);
                return Err(error);
            }
        }
    } else {
        None
    };

    technical_details.push(match backup_path.as_ref() {
        Some(path) => format!("Original backup created and verified: {}", path.display()),
        None => "Original backup disabled by user preference".to_owned(),
    });
    stage_timings.push(format!(
        "Backup creation and verification: {:.2} s",
        backup_started.elapsed().as_secs_f64()
    ));
    let replacement_started = Instant::now();
    let source_after_backup = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) => {
            if let Some(backup) = &backup_path {
                let _ = fs::remove_file(backup);
            }
            let _ = fs::remove_dir_all(&temp_dir);
            return Err(format!(
                "Could not recheck source image after creating backup: {error}"
            ));
        }
    };
    if !source_after_backup.file_type().is_file()
        || source_after_backup.dev() != source_metadata.dev()
        || source_after_backup.ino() != source_metadata.ino()
        || source_after_backup.nlink() != source_metadata.nlink()
        || source_after_backup.uid() != source_metadata.uid()
        || source_after_backup.gid() != source_metadata.gid()
        || source_after_backup.mode() != source_metadata.mode()
        || source_after_backup.ctime() != source_metadata.ctime()
        || source_after_backup.ctime_nsec() != source_metadata.ctime_nsec()
        || source_after_backup.len() != original_bytes
        || (original_modified.is_some() && source_after_backup.modified().ok() != original_modified)
    {
        if let Some(backup) = &backup_path {
            let _ = fs::remove_file(backup);
        }
        let _ = fs::remove_dir_all(&temp_dir);
        return Err("The source image changed while its backup was being created. The original was not replaced.".to_owned());
    }

    if let Err(error) = ensure_image_not_in_use(path, Some(source_lock.as_raw_fd())) {
        if let Some(backup) = &backup_path {
            let _ = fs::remove_file(backup);
        }
        let _ = fs::remove_dir_all(&temp_dir);
        return Err(error);
    }

    if backup_path.is_some() {
        if let Err(error) = sync_directory(parent) {
            if let Some(backup) = &backup_path {
                let _ = fs::remove_file(backup);
            }
            let _ = fs::remove_dir_all(&temp_dir);
            return Err(format!(
                "Could not make the original backup directory entry durable: {error}"
            ));
        }
    }

    // Keep a rollback name until the new image has been installed. The .bak
    // file is an independent copy and is never allowed to overwrite an older backup.
    if let Err(error) = rename_file(path, &rollback_path) {
        if let Some(backup) = &backup_path {
            let _ = fs::remove_file(backup);
        }
        let _ = fs::remove_dir_all(&temp_dir);
        return Err(format!(
            "Could not stage the original image for replacement: {error}"
        ));
    }
    if let Err(error) = sync_directory(parent).and_then(|()| sync_directory(&temp_dir)) {
        return match restore_original(&rollback_path, path, parent, &temp_dir, rename_file) {
            Ok(()) => {
                if let Some(backup) = &backup_path {
                    let _ = fs::remove_file(backup);
                }
                let _ = fs::remove_dir_all(&temp_dir);
                Err(format!(
                    "Could not make the staged original durable; original restored and directory entries synchronized: {error}"
                ))
            }
            Err(RestoreError::Rename(restore_error)) => Err(format!(
                "Could not make the staged original durable ({error}) or restore it ({restore_error}). The original remains at {}{}.",
                rollback_path.display(),
                backup_path
                    .as_ref()
                    .map(|path| format!(" and {}", path.display()))
                    .unwrap_or_default()
            )),
            Err(RestoreError::Sync(sync_error)) => Err(format!(
                "The original was restored to {}, but its directory changes could not be confirmed durable ({sync_error}); the initial staging sync also failed ({error}).{}",
                path.display(),
                backup_path
                    .as_ref()
                    .map(|path| format!(" Backup retained at {}.", path.display()))
                    .unwrap_or_default()
            )),
        };
    }
    if let Err(error) = rename_file(&temp_output, path) {
        return match restore_original(&rollback_path, path, parent, &temp_dir, rename_file) {
            Ok(()) => {
                if let Some(backup) = &backup_path {
                    let _ = fs::remove_file(backup);
                }
                let _ = fs::remove_dir_all(&temp_dir);
                Err(format!(
                    "Could not install compressed image; original restored and directory entries synchronized: {error}"
                ))
            }
            Err(RestoreError::Rename(rollback_error)) => Err(format!(
                "Could not install compressed image ({error}) and automatic restoration failed ({rollback_error}). The original remains at {}{}.",
                rollback_path.display(),
                backup_path
                    .as_ref()
                    .map(|path| format!(" and {}", path.display()))
                    .unwrap_or_default()
            )),
            Err(RestoreError::Sync(sync_error)) => Err(format!(
                "Could not install compressed image ({error}). The original was restored to {}, but its directory changes could not be confirmed durable ({sync_error}).{}",
                path.display(),
                backup_path
                    .as_ref()
                    .map(|path| format!(" Backup retained at {}.", path.display()))
                    .unwrap_or_default()
            )),
        };
    }

    if let Err(error) = sync_directory(&temp_dir).and_then(|()| sync_directory(parent)) {
        return Err(format!(
            "The compressed image was installed, but its directory changes could not be flushed to disk ({error}). The original is retained at {}{}; do not remove that recovery file until the image has been verified.",
            rollback_path.display(),
            backup_path
                .as_ref()
                .map(|path| format!(" and {}", path.display()))
                .unwrap_or_default()
        ));
    }

    let _ = fs::remove_dir_all(&temp_dir);
    let _ = sync_directory(parent);
    technical_details
        .push("Atomic replacement and directory synchronization: completed".to_owned());
    stage_timings.push(format!(
        "Installation and synchronization: {:.2} s",
        replacement_started.elapsed().as_secs_f64()
    ));
    stage_timings.push(format!(
        "Total optimization time: {:.2} s",
        diagnostic_started.elapsed().as_secs_f64()
    ));
    let actual_savings_percent = if original_bytes == 0 {
        0.0
    } else {
        (original_bytes as f64 - compressed_bytes as f64) * 100.0 / original_bytes as f64
    };

    Ok(CompressionRunResult {
        original_bytes,
        compressed_bytes,
        actual_savings_percent,
        estimated_deflate_savings_percent,
        backup_path,
        technical_details: {
            let mut details = technical_details;
            details.push(format!(
                "Final physical file size: {compressed_bytes} bytes"
            ));
            details.push(format!(
                "Actual space savings: {:.2}%",
                actual_savings_percent
            ));
            details.push(format!(
                "Actual space change: {} bytes",
                original_bytes as i128 - compressed_bytes as i128
            ));
            details.push("Final image verification: passed".to_owned());
            details
        },
        stage_timings,
        algorithm: if format == ImageFormat::Qcow2 {
            "DEFLATE / zlib"
        } else {
            "DEFLATE"
        },
    })
}

fn run_conversion(
    source: &Path,
    target: &Path,
    format: ImageFormat,
    details: &ImageDetails,
    execute: &QemuExecutor,
) -> Result<(), String> {
    let mut args: Vec<OsString> = vec!["convert".into()];
    if format == ImageFormat::Qcow2 {
        args.push("--bitmaps".into());
    }
    args.extend([
        "-p".into(),
        "-c".into(),
        "-f".into(),
        qemu_format_name(format).into(),
        "-O".into(),
        qemu_format_name(format).into(),
    ]);

    match format {
        ImageFormat::Qcow2 => {
            let compatibility = details
                .qcow2
                .as_ref()
                .and_then(|qcow2| qcow2.compatibility.as_deref())
                .unwrap_or("1.1");
            args.push("-o".into());
            args.push(format!("compat={compatibility},compression_type=zlib").into());
        }
        ImageFormat::Vmdk => {
            args.push("-o".into());
            args.push("subformat=streamOptimized".into());
        }
        _ => {}
    }

    args.push(source.as_os_str().to_owned());
    args.push(target.as_os_str().to_owned());
    let output =
        execute(&args).map_err(|error| format!("Could not start qemu-img convert: {error}"))?;
    if !output.status.success() {
        return Err(format!(
            "qemu-img compression failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(())
}

fn qcow2_bitmaps(info: &serde_json::Value) -> Vec<serde_json::Value> {
    info.get("format-specific")
        .and_then(|value| value.get("data"))
        .and_then(|value| value.get("bitmaps"))
        .and_then(serde_json::Value::as_array)
        .cloned()
        .unwrap_or_default()
}

fn read_image_info(path: &Path, execute: &QemuExecutor) -> Result<serde_json::Value, String> {
    let output = execute(&[
        "info".into(),
        "--output=json".into(),
        path.as_os_str().to_owned(),
    ])
    .map_err(|error| format!("Could not start qemu-img info: {error}"))?;
    if !output.status.success() {
        return Err(format!(
            "qemu-img info failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    serde_json::from_slice(&output.stdout)
        .map_err(|error| format!("qemu-img info returned invalid JSON: {error}"))
}

fn create_temp_directory(parent: &Path) -> Result<PathBuf, String> {
    for _ in 0..100 {
        let sequence = TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed);
        let path = parent.join(format!(
            ".boxes-image-optimizer-{}-{sequence}",
            std::process::id()
        ));
        let mut builder = fs::DirBuilder::new();
        builder.mode(0o700);
        match builder.create(&path) {
            Ok(()) => return Ok(path),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => {
                return Err(format!(
                    "Could not create a private temporary directory beside the image: {error}"
                ));
            }
        }
    }
    Err("Could not reserve a unique temporary directory beside the image.".to_owned())
}

fn create_backup_copy(
    path: &Path,
    expected_size: u64,
    _permissions: fs::Permissions,
) -> Result<PathBuf, String> {
    for _ in 0..10_001 {
        let candidate = next_backup_path(path)?;
        let mut destination = match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&candidate)
        {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => {
                return Err(format!(
                    "Could not create the original .bak copy without overwriting an existing file: {error}"
                ));
            }
        };

        let mut source = match File::open(path) {
            Ok(file) => file,
            Err(error) => {
                drop(destination);
                let _ = fs::remove_file(&candidate);
                return Err(format!(
                    "Could not open the original image for backup: {error}"
                ));
            }
        };
        let copied = match io::copy(&mut source, &mut destination) {
            Ok(bytes) => bytes,
            Err(error) => {
                drop(destination);
                let _ = fs::remove_file(&candidate);
                return Err(format!(
                    "Could not finish copying the original image to .bak: {error}"
                ));
            }
        };
        if copied != expected_size {
            drop(destination);
            let _ = fs::remove_file(&candidate);
            return Err(
                "The .bak copy size did not match the original image. Compression was cancelled."
                    .to_owned(),
            );
        }
        if let Err(error) = destination.sync_all() {
            drop(destination);
            let _ = fs::remove_file(&candidate);
            return Err(format!(
                "Could not flush the original .bak copy to disk: {error}"
            ));
        }
        drop(destination);
        match files_are_identical(path, &candidate) {
            Ok(true) => {}
            Ok(false) => {
                let _ = fs::remove_file(&candidate);
                return Err(
                    "The .bak copy did not match the original image byte for byte. Compression was cancelled."
                        .to_owned(),
                );
            }
            Err(error) => {
                let _ = fs::remove_file(&candidate);
                return Err(format!(
                    "Could not verify the .bak copy against the original image: {error}"
                ));
            }
        }
        if let Err(error) = copy_file_metadata(path, &candidate) {
            let _ = fs::remove_file(&candidate);
            return Err(format!(
                "Could not preserve ownership, permissions, ACLs, or extended attributes on the .bak copy: {error}"
            ));
        }
        if let Err(error) = File::open(&candidate).and_then(|file| file.sync_all()) {
            let _ = fs::remove_file(&candidate);
            return Err(format!("Could not flush .bak metadata to disk: {error}"));
        }
        return Ok(candidate);
    }
    Err("Could not reserve an unused incremented .bak filename.".to_owned())
}

/// Copy Unix ownership, mode bits, POSIX ACLs, and extended attributes.
///
/// POSIX ACLs and SELinux labels are represented as extended attributes on
/// Linux. Ownership is applied before permissions because chown may clear
/// set-user-ID and set-group-ID mode bits.
fn copy_file_metadata(source: &Path, destination: &Path) -> io::Result<()> {
    let source_metadata = fs::metadata(source)?;
    let destination_file = OpenOptions::new()
        .read(true)
        .write(true)
        .open(destination)?;
    let destination_metadata = destination_file.metadata()?;

    if destination_metadata.uid() != source_metadata.uid()
        || destination_metadata.gid() != source_metadata.gid()
    {
        // SAFETY: the descriptor is valid and owned by destination_file.
        let result = unsafe {
            libc::fchown(
                destination_file.as_raw_fd(),
                source_metadata.uid(),
                source_metadata.gid(),
            )
        };
        if result == -1 {
            return Err(io::Error::last_os_error());
        }
    }

    fs::set_permissions(destination, source_metadata.permissions())?;

    for name in xattr::list(source)? {
        if let Some(value) = xattr::get(source, &name)? {
            // Avoid privileged relabeling when the temporary file already has
            // the same inherited SELinux label or other filesystem attribute.
            if xattr::get(destination, &name)?.as_deref() != Some(value.as_slice()) {
                xattr::set(destination, &name, &value)?;
            }
        }
    }

    Ok(())
}

fn files_are_identical(left: &Path, right: &Path) -> io::Result<bool> {
    let mut left = File::open(left)?;
    let mut right = File::open(right)?;
    let mut left_buffer = [0_u8; 64 * 1024];
    let mut right_buffer = [0_u8; 64 * 1024];

    loop {
        let left_read = read_chunk(&mut left, &mut left_buffer)?;
        let right_read = read_chunk(&mut right, &mut right_buffer)?;
        if left_read != right_read || left_buffer[..left_read] != right_buffer[..right_read] {
            return Ok(false);
        }
        if left_read == 0 {
            return Ok(true);
        }
    }
}

fn read_chunk(reader: &mut File, buffer: &mut [u8]) -> io::Result<usize> {
    let mut total = 0;
    while total < buffer.len() {
        match reader.read(&mut buffer[total..])? {
            0 => break,
            bytes_read => total += bytes_read,
        }
    }
    Ok(total)
}

/// Refuse files with multiple hard links because atomic path replacement would
/// leave the other names pointing at the old image contents.
fn ensure_single_link(metadata: &fs::Metadata) -> Result<(), String> {
    if metadata.nlink() != 1 {
        return Err(
            "This image has multiple hard links. Compression is blocked because replacing one path would leave the other links pointing to the original image.".to_owned(),
        );
    }
    Ok(())
}

/// Acquire QEMU-compatible exclusive OFD locking for the complete image.
///
/// QEMU uses Linux OFD byte-range locks by default. Locking the complete file
/// conflicts with those ranges and remains held across the final backup and
/// replacement sequence.
fn acquire_exclusive_image_lock(path: &Path) -> Result<File, String> {
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .open(path)
        .map_err(|error| {
            format!(
                "Could not open the image for an exclusive safety lock; optimization is blocked: {error}"
            )
        })?;

    // SAFETY: `libc::flock` contains only integer fields; zero is a valid initial value.
    let mut lock: libc::flock = unsafe { std::mem::zeroed() };
    lock.l_type = libc::F_WRLCK as libc::c_short;
    lock.l_whence = libc::SEEK_SET as libc::c_short;
    lock.l_start = 0;
    lock.l_len = 0;
    lock.l_pid = 0;

    // SAFETY: `file` owns a valid descriptor and `lock` points to a valid flock structure.
    let result = unsafe { libc::fcntl(file.as_raw_fd(), libc::F_OFD_SETLK, &lock) };
    if result == -1 {
        let error = io::Error::last_os_error();
        return Err(format!(
            "Could not obtain an exclusive QEMU-compatible image lock. Another application may be using the image, or the filesystem may not support the required lock. Optimization was cancelled: {error}"
        ));
    }

    Ok(file)
}

/// Permanently remove a discovered image after validating its location and exclusive access.
///
/// Only regular, single-link files below one of the supplied discovery roots are
/// eligible. The QEMU-compatible lock remains held until the directory entry is
/// removed and the parent directory has been synchronized.
pub fn delete_image_file(path: &Path, allowed_roots: &[PathBuf]) -> Result<(), String> {
    let metadata = fs::symlink_metadata(path)
        .map_err(|error| format!("Could not inspect the selected image: {error}"))?;
    if !metadata.file_type().is_file() {
        return Err("Deletion is allowed only for regular image files; symbolic links and special files are refused.".to_owned());
    }
    ensure_single_link(&metadata)?;

    let parent = path
        .parent()
        .ok_or_else(|| "The image has no parent directory.".to_owned())?;
    let canonical_parent = fs::canonicalize(parent)
        .map_err(|error| format!("Could not resolve the image directory: {error}"))?;
    let allowed = allowed_roots.iter().any(|root| {
        fs::canonicalize(root)
            .ok()
            .is_some_and(|canonical_root| canonical_parent.starts_with(canonical_root))
    });
    if !allowed {
        return Err("Deletion is restricted to image files inside the configured GNOME Boxes image folders.".to_owned());
    }

    ensure_image_not_in_use(path, None)?;
    let lock = acquire_exclusive_image_lock(path)?;
    ensure_image_not_in_use(path, Some(lock.as_raw_fd()))?;

    let current = fs::symlink_metadata(path)
        .map_err(|error| format!("Could not revalidate the image before deletion: {error}"))?;
    if !current.file_type().is_file()
        || current.dev() != metadata.dev()
        || current.ino() != metadata.ino()
        || current.len() != metadata.len()
        || current.nlink() != 1
    {
        return Err("The image changed after confirmation. Deletion was cancelled.".to_owned());
    }

    fs::remove_file(path).map_err(|error| format!("Could not delete the image file: {error}"))?;
    sync_directory(&canonical_parent).map_err(|error| {
        format!("The image was deleted, but its directory could not be synchronized: {error}")
    })?;
    Ok(())
}

/// Refuse to optimize an image while any visible process has it open.
///
/// Device and inode identity are used instead of path strings so alternate
/// paths and symlinks to the same file are detected.
pub fn ensure_image_not_in_use(path: &Path, ignored_fd: Option<i32>) -> Result<(), String> {
    let metadata =
        fs::metadata(path).map_err(|error| format!("Could not inspect image usage: {error}"))?;
    let device = metadata.dev();
    let inode = metadata.ino();
    let proc_entries = fs::read_dir("/proc").map_err(|error| {
        format!("Could not inspect running processes; optimization is blocked: {error}")
    })?;

    for process_entry in proc_entries {
        let process_entry = process_entry.map_err(|error| {
            format!("Could not inspect running processes; optimization is blocked: {error}")
        })?;
        let process_name = process_entry.file_name();
        if !process_name
            .to_string_lossy()
            .bytes()
            .all(|byte| byte.is_ascii_digit())
            || process_name.is_empty()
        {
            continue;
        }

        let process_path = process_entry.path();
        let descriptors_path = process_path.join("fd");
        let descriptors = match fs::read_dir(&descriptors_path) {
            Ok(descriptors) => descriptors,
            // Processes may exit or become inaccessible while /proc is scanned.
            // Their descriptors cannot be attributed reliably from this process.
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::PermissionDenied
                ) =>
            {
                continue;
            }
            Err(_) => continue,
        };

        for descriptor in descriptors.flatten() {
            if process_name.to_string_lossy() == std::process::id().to_string()
                && ignored_fd
                    .is_some_and(|fd| descriptor.file_name().to_string_lossy() == fd.to_string())
            {
                continue;
            }

            let descriptor_metadata = match fs::metadata(descriptor.path()) {
                Ok(metadata) => metadata,
                Err(_) => continue,
            };
            if descriptor_metadata.dev() == device && descriptor_metadata.ino() == inode {
                let pid = process_name.to_string_lossy();
                let name = fs::read_to_string(process_path.join("comm"))
                    .ok()
                    .map(|name| name.trim().to_owned())
                    .filter(|name| !name.is_empty())
                    .unwrap_or_else(|| "unknown process".to_owned());
                return Err(format!(
                    "This image is currently open by process {name} (PID {pid}). Close the application or shut down the virtual machine using it, then try again. The image was not modified."
                ));
            }
        }
    }

    Ok(())
}

enum RestoreError {
    Rename(io::Error),
    Sync(io::Error),
}

fn restore_original(
    rollback_path: &Path,
    original_path: &Path,
    parent: &Path,
    temp_dir: &Path,
    rename_file: &FileRenamer,
) -> Result<(), RestoreError> {
    rename_file(rollback_path, original_path).map_err(RestoreError::Rename)?;
    // Both directory entries changed: the original name was recreated in the
    // parent and removed from the private staging directory.
    sync_directory(parent)
        .and_then(|()| sync_directory(temp_dir))
        .map_err(RestoreError::Sync)
}

fn sync_directory(path: &Path) -> io::Result<()> {
    File::open(path)?.sync_all()
}

fn next_backup_path(path: &Path) -> Result<PathBuf, String> {
    let file_name = path
        .file_name()
        .ok_or_else(|| "The image path has no filename for a backup.".to_owned())?
        .to_string_lossy();
    let first = path.with_file_name(format!("{file_name}.bak"));
    if fs::symlink_metadata(&first).is_err() {
        return Ok(first);
    }
    for index in 1..=10_000_u32 {
        let candidate = path.with_file_name(format!("{file_name}.bak.{index}"));
        if fs::symlink_metadata(&candidate).is_err() {
            return Ok(candidate);
        }
    }
    Err("Could not find an available incremented .bak filename.".to_owned())
}

fn qemu_format_name(format: ImageFormat) -> &'static str {
    match format {
        ImageFormat::Qcow => "qcow",
        ImageFormat::Qcow2 => "qcow2",
        ImageFormat::Raw => "raw",
        ImageFormat::Vdi => "vdi",
        ImageFormat::Vmdk => "vmdk",
        ImageFormat::Vhd => "vpc",
        ImageFormat::Vhdx => "vhdx",
    }
}

#[cfg(test)]
mod tests {
    use super::{
        acquire_exclusive_image_lock, copy_file_metadata, create_backup_copy,
        create_temp_directory, delete_image_file, ensure_image_not_in_use, ensure_single_link,
        next_backup_path, qemu_format_name,
    };
    use crate::core::discovery::{ImageDetails, ImageFormat, VmdkDetails};
    use std::ffi::OsString;
    use std::fs;
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    use std::os::unix::process::ExitStatusExt;
    use std::path::PathBuf;
    use std::process::Output;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

    static TEST_SEQUENCE: AtomicU64 = AtomicU64::new(0);

    fn test_directory(label: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!(
            "boxes-image-optimizer-{label}-{}-{}",
            std::process::id(),
            TEST_SEQUENCE.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&root).expect("create test directory");
        root
    }

    #[test]
    fn backup_integrity_comparison_detects_same_size_content_changes() {
        let root = test_directory("backup-integrity");
        let original = root.join("original");
        let backup = root.join("backup");
        fs::write(&original, b"same-size-original").expect("write original");
        fs::write(&backup, b"same-size-altered!").expect("write altered backup");

        assert_eq!(
            fs::metadata(&original).expect("original metadata").len(),
            fs::metadata(&backup).expect("backup metadata").len()
        );
        assert!(!super::files_are_identical(&original, &backup).expect("compare files"));

        fs::write(&backup, b"same-size-original").expect("restore matching backup");
        assert!(super::files_are_identical(&original, &backup).expect("compare matching files"));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn exclusive_image_lock_blocks_a_second_qemu_style_lock() {
        let root = test_directory("exclusive-image-lock");
        let image = root.join("disk.qcow2");
        fs::write(&image, b"virtual disk").expect("create image");

        let first_lock =
            acquire_exclusive_image_lock(&image).expect("acquire first exclusive lock");
        let second_lock = acquire_exclusive_image_lock(&image);
        assert!(second_lock.is_err());

        drop(first_lock);
        acquire_exclusive_image_lock(&image).expect("lock is available after release");
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn refuses_images_with_multiple_hard_links() {
        let root = test_directory("multiple-hard-links");
        let image = root.join("disk.qcow2");
        let second_name = root.join("disk-alias.qcow2");
        fs::write(&image, b"virtual disk").expect("create image");
        fs::hard_link(&image, &second_name).expect("create hard link");

        let metadata = fs::symlink_metadata(&image).expect("read image metadata");
        assert_eq!(metadata.nlink(), 2);
        let error = ensure_single_link(&metadata).expect_err("hard-linked image must be refused");
        assert!(error.contains("multiple hard links"));

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn permanently_deletes_only_the_selected_image_and_preserves_backups() {
        let root = test_directory("safe-image-deletion");
        let image = root.join("disk.qcow2");
        let backup = root.join("disk.qcow2.bak");
        fs::write(&image, b"image data").expect("create image");
        fs::write(&backup, b"backup data").expect("create backup");

        delete_image_file(&image, std::slice::from_ref(&root))
            .expect("delete image below the allowed root");

        assert!(!image.exists());
        assert_eq!(
            fs::read(&backup).expect("read preserved backup"),
            b"backup data"
        );
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn refuses_to_delete_an_image_open_by_another_process() {
        let root = test_directory("image-deletion-in-use");
        let image = root.join("disk.qcow2");
        fs::write(&image, b"image data").expect("create image");
        let open_handle = fs::File::open(&image).expect("open image");

        let error = delete_image_file(&image, std::slice::from_ref(&root))
            .expect_err("open image must not be deleted");

        assert!(error.contains("currently open"));
        assert!(image.exists());
        drop(open_handle);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn refuses_to_delete_images_outside_allowed_roots() {
        let root = test_directory("image-deletion-outside-root");
        let allowed = test_directory("image-deletion-allowed-root");
        let image = root.join("disk.qcow2");
        fs::write(&image, b"image data").expect("create image");

        let error = delete_image_file(&image, std::slice::from_ref(&allowed))
            .expect_err("outside image must be refused");

        assert!(error.contains("restricted"));
        assert!(image.exists());
        let _ = fs::remove_dir_all(root);
        let _ = fs::remove_dir_all(allowed);
    }

    #[test]
    fn copies_owner_permissions_and_extended_attributes() {
        let root = test_directory("file-metadata-copy");
        let source = root.join("source");
        let destination = root.join("destination");
        fs::write(&source, b"source data").expect("create source");
        fs::write(&destination, b"destination data").expect("create destination");
        fs::set_permissions(&source, fs::Permissions::from_mode(0o640))
            .expect("set source permissions");
        xattr::set(&source, "user.boxes-image-optimizer-test", b"metadata")
            .expect("set source extended attribute");

        copy_file_metadata(&source, &destination).expect("copy source metadata");

        let source_metadata = fs::metadata(&source).expect("source metadata");
        let destination_metadata = fs::metadata(&destination).expect("destination metadata");
        assert_eq!(destination_metadata.uid(), source_metadata.uid());
        assert_eq!(destination_metadata.gid(), source_metadata.gid());
        assert_eq!(destination_metadata.permissions().mode() & 0o7777, 0o640);
        assert_eq!(
            xattr::get(&destination, "user.boxes-image-optimizer-test")
                .expect("read destination attribute"),
            Some(b"metadata".to_vec())
        );

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn detects_image_open_by_current_process() {
        let root = test_directory("image-in-use");
        let image = root.join("disk.qcow2");
        fs::write(&image, b"virtual disk").expect("create image");
        let open_handle = fs::File::open(&image).expect("open image");

        let error = ensure_image_not_in_use(&image, None).expect_err("open image must be detected");
        assert!(error.contains("PID"));
        assert!(error.contains("not modified"));

        drop(open_handle);
        // Process-wide descriptor scanning can observe unrelated transient file
        // activity from other concurrently running tests. Detection is the
        // deterministic behavior this test needs to verify.
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn parent_directory_can_be_synchronized() {
        let root = test_directory("directory-sync");
        super::sync_directory(&root).expect("synchronize test directory");
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn increments_backup_names_without_overwriting_existing_files() {
        let root = std::env::temp_dir().join(format!(
            "boxes-image-optimizer-backup-test-{}",
            std::process::id()
        ));
        fs::create_dir_all(&root).expect("create test directory");
        let image = root.join("disk.qcow2");
        fs::write(&image, b"image").expect("create image");
        assert_eq!(
            next_backup_path(&image).expect("first backup"),
            root.join("disk.qcow2.bak")
        );
        fs::write(root.join("disk.qcow2.bak"), b"backup").expect("create first backup");
        assert_eq!(
            next_backup_path(&image).expect("second backup"),
            root.join("disk.qcow2.bak.1")
        );
        fs::write(root.join("disk.qcow2.bak.1"), b"backup").expect("create second backup");
        assert_eq!(
            next_backup_path(&image).expect("third backup"),
            root.join("disk.qcow2.bak.2")
        );
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn backup_is_an_independent_copy_of_the_original_file() {
        let root = std::env::temp_dir().join(format!(
            "boxes-image-optimizer-backup-copy-test-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).expect("create test directory");
        let image = root.join("disk.qcow2");
        fs::write(&image, b"original image bytes").expect("create source image");
        let metadata = fs::metadata(&image).expect("source metadata");
        let backup = super::create_backup_copy(&image, metadata.len(), metadata.permissions())
            .expect("create independent backup");

        assert_eq!(
            fs::read(&backup).expect("read backup"),
            b"original image bytes"
        );
        fs::write(&image, b"new compressed image").expect("replace source contents");
        assert_eq!(
            fs::read(&backup).expect("read unchanged backup"),
            b"original image bytes"
        );
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn backup_creation_never_overwrites_existing_backup_or_symlink() {
        let root = test_directory("backup-collision-test");
        let image = root.join("disk.qcow2");
        fs::write(&image, b"original image").expect("create source image");

        let first_backup = root.join("disk.qcow2.bak");
        fs::write(&first_backup, b"keep this backup").expect("create existing backup");
        let symlink_backup = root.join("disk.qcow2.bak.1");
        #[cfg(unix)]
        std::os::unix::fs::symlink(&first_backup, &symlink_backup)
            .expect("create backup-name symlink");

        let metadata = fs::metadata(&image).expect("source metadata");
        let backup = create_backup_copy(&image, metadata.len(), metadata.permissions())
            .expect("create next backup");

        assert_eq!(backup, root.join("disk.qcow2.bak.2"));
        assert_eq!(
            fs::read(&first_backup).expect("read existing backup"),
            b"keep this backup"
        );
        assert_eq!(
            fs::read(&backup).expect("read new backup"),
            b"original image"
        );
        assert!(
            fs::symlink_metadata(&symlink_backup)
                .expect("inspect symlink")
                .file_type()
                .is_symlink()
        );

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn temporary_directory_is_private_and_created_beside_image() {
        let root = test_directory("temporary-directory-test");
        let temp_dir = create_temp_directory(&root).expect("create private temporary directory");
        let metadata = fs::metadata(&temp_dir).expect("temporary directory metadata");

        assert_eq!(temp_dir.parent(), Some(root.as_path()));
        assert_eq!(metadata.permissions().mode() & 0o777, 0o700);

        let _ = fs::remove_dir_all(root);
    }

    fn mock_qemu_output(success: bool, stdout: &[u8]) -> Output {
        Output {
            status: std::process::ExitStatus::from_raw(if success { 0 } else { 1 }),
            stdout: stdout.to_vec(),
            stderr: if success {
                Vec::new()
            } else {
                b"simulated QEMU failure".to_vec()
            },
        }
    }

    fn mock_vmdk_details() -> ImageDetails {
        ImageDetails {
            vmdk: Some(VmdkDetails {
                create_type: Some("streamOptimized".to_owned()),
            }),
            ..ImageDetails::default()
        }
    }

    const MOCK_VMDK_INFO: &[u8] = br#"{
        "format": "vmdk",
        "virtual-size": 4096,
        "format-specific": {"type": "vmdk", "data": {"create-type": "streamOptimized"}}
    }"#;

    #[test]
    fn conversion_failure_leaves_original_untouched() {
        let root = test_directory("conversion-failure");
        let image = root.join("disk.vmdk");
        fs::write(&image, b"original virtual disk").expect("create source image");
        let execute = |args: &[OsString]| match args.first().and_then(|arg| arg.to_str()) {
            Some("info") => Ok(mock_qemu_output(true, MOCK_VMDK_INFO)),
            Some("convert") => Ok(mock_qemu_output(false, b"conversion failed")),
            command => panic!("unexpected QEMU command: {command:?}"),
        };

        let result = super::compress_image_in_place_with_executor(
            &image,
            ImageFormat::Vmdk,
            &mock_vmdk_details(),
            true,
            &execute,
        );

        assert!(result.is_err());
        assert_eq!(
            fs::read(&image).expect("read original image"),
            b"original virtual disk"
        );
        assert!(!root.join("disk.vmdk.bak").exists());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn comparison_failure_leaves_original_untouched_and_creates_no_backup() {
        let root = test_directory("comparison-failure");
        let image = root.join("disk.vmdk");
        fs::write(&image, b"original virtual disk").expect("create source image");
        let execute = |args: &[OsString]| match args.first().and_then(|arg| arg.to_str()) {
            Some("info") => Ok(mock_qemu_output(true, MOCK_VMDK_INFO)),
            Some("convert") => {
                fs::copy(&args[args.len() - 2], &args[args.len() - 1])
                    .expect("write simulated converted image");
                Ok(mock_qemu_output(true, b""))
            }
            Some("compare") => Ok(mock_qemu_output(false, b"images differ")),
            command => panic!("unexpected QEMU command: {command:?}"),
        };

        let result = super::compress_image_in_place_with_executor(
            &image,
            ImageFormat::Vmdk,
            &mock_vmdk_details(),
            true,
            &execute,
        );

        assert!(result.is_err());
        assert_eq!(
            fs::read(&image).expect("read original image"),
            b"original virtual disk"
        );
        assert!(!root.join("disk.vmdk.bak").exists());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn backup_failure_leaves_original_untouched_and_skips_replacement() {
        let root = test_directory("backup-failure");
        let image = root.join("disk.vmdk");
        fs::write(&image, b"original virtual disk").expect("create source image");
        let execute = |args: &[OsString]| match args.first().and_then(|arg| arg.to_str()) {
            Some("info") => Ok(mock_qemu_output(true, MOCK_VMDK_INFO)),
            Some("convert") => {
                fs::copy(&args[args.len() - 2], &args[args.len() - 1])
                    .expect("write simulated converted image");
                Ok(mock_qemu_output(true, b""))
            }
            Some("compare") => Ok(mock_qemu_output(true, b"")),
            command => panic!("unexpected QEMU command: {command:?}"),
        };
        let backup_failure = |_: &std::path::Path, _: u64, _: fs::Permissions| {
            Err("simulated backup failure".to_owned())
        };
        let rename_calls = Arc::new(AtomicUsize::new(0));
        let call_count = Arc::clone(&rename_calls);
        let rename_file = move |source: &std::path::Path, destination: &std::path::Path| {
            call_count.fetch_add(1, Ordering::SeqCst);
            fs::rename(source, destination)
        };

        let result = super::compress_image_in_place_with_operations(
            &image,
            ImageFormat::Vmdk,
            &mock_vmdk_details(),
            true,
            &execute,
            &backup_failure,
            &rename_file,
        );

        assert!(result.is_err());
        assert_eq!(
            rename_calls.load(Ordering::SeqCst),
            0,
            "replacement must not start"
        );
        assert_eq!(
            fs::read(&image).expect("read original image"),
            b"original virtual disk"
        );
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn source_modified_during_compression_is_not_replaced() {
        let root = test_directory("source-modified");
        let image = root.join("disk.vmdk");
        fs::write(&image, b"original virtual disk").expect("create source image");

        let source_to_modify = image.clone();
        let execute = move |args: &[OsString]| match args.first().and_then(|arg| arg.to_str()) {
            Some("info") => Ok(mock_qemu_output(true, MOCK_VMDK_INFO)),
            Some("convert") => {
                fs::copy(&args[args.len() - 2], &args[args.len() - 1])
                    .expect("write simulated converted image");
                Ok(mock_qemu_output(true, b""))
            }
            Some("compare") => {
                fs::write(&source_to_modify, b"externally modified virtual disk")
                    .expect("simulate external source modification");
                Ok(mock_qemu_output(true, b""))
            }
            command => panic!("unexpected QEMU command: {command:?}"),
        };

        let backup_calls = Arc::new(AtomicUsize::new(0));
        let backup_count = Arc::clone(&backup_calls);
        let create_backup = move |_: &std::path::Path, _: u64, _: fs::Permissions| {
            backup_count.fetch_add(1, Ordering::SeqCst);
            Err("backup should not be attempted".to_owned())
        };
        let rename_calls = Arc::new(AtomicUsize::new(0));
        let rename_count = Arc::clone(&rename_calls);
        let rename_file = move |source: &std::path::Path, destination: &std::path::Path| {
            rename_count.fetch_add(1, Ordering::SeqCst);
            fs::rename(source, destination)
        };

        let result = super::compress_image_in_place_with_operations(
            &image,
            ImageFormat::Vmdk,
            &mock_vmdk_details(),
            true,
            &execute,
            &create_backup,
            &rename_file,
        );

        assert!(result.is_err());
        assert!(
            result
                .expect_err("modified source must cancel compression")
                .contains("source image changed during compression")
        );
        assert_eq!(
            fs::read(&image).expect("read externally modified source"),
            b"externally modified virtual disk"
        );
        assert_eq!(backup_calls.load(Ordering::SeqCst), 0);
        assert_eq!(rename_calls.load(Ordering::SeqCst), 0);
        assert!(!root.join("disk.vmdk.bak").exists());

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn failed_installation_restores_original_image() {
        let root = test_directory("install-rollback");
        let image = root.join("disk.vmdk");
        fs::write(&image, b"original virtual disk").expect("create source image");
        let execute = |args: &[OsString]| match args.first().and_then(|arg| arg.to_str()) {
            Some("info") => Ok(mock_qemu_output(true, MOCK_VMDK_INFO)),
            Some("convert") => {
                fs::copy(&args[args.len() - 2], &args[args.len() - 1])
                    .expect("write simulated converted image");
                Ok(mock_qemu_output(true, b""))
            }
            Some("compare") => Ok(mock_qemu_output(true, b"")),
            command => panic!("unexpected QEMU command: {command:?}"),
        };
        let rename_calls = Arc::new(AtomicUsize::new(0));
        let call_count = Arc::clone(&rename_calls);
        let rename_file = move |source: &std::path::Path, destination: &std::path::Path| {
            let call = call_count.fetch_add(1, Ordering::SeqCst) + 1;
            if call == 2 {
                return Err(std::io::Error::other("simulated installation failure"));
            }
            fs::rename(source, destination)
        };

        let result = super::compress_image_in_place_with_operations(
            &image,
            ImageFormat::Vmdk,
            &mock_vmdk_details(),
            false,
            &execute,
            &|source, size, permissions| create_backup_copy(source, size, permissions),
            &rename_file,
        );

        assert!(result.is_err());
        assert_eq!(
            rename_calls.load(Ordering::SeqCst),
            3,
            "rollback must be attempted"
        );
        assert_eq!(
            fs::read(&image).expect("read restored original image"),
            b"original virtual disk"
        );
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn staging_failure_leaves_original_at_its_original_path() {
        let root = test_directory("stage-failure");
        let image = root.join("disk.vmdk");
        fs::write(&image, b"original virtual disk").expect("create source image");
        let execute = |args: &[OsString]| match args.first().and_then(|arg| arg.to_str()) {
            Some("info") => Ok(mock_qemu_output(true, MOCK_VMDK_INFO)),
            Some("convert") => {
                fs::copy(&args[args.len() - 2], &args[args.len() - 1])
                    .expect("write simulated converted image");
                Ok(mock_qemu_output(true, b""))
            }
            Some("compare") => Ok(mock_qemu_output(true, b"")),
            command => panic!("unexpected QEMU command: {command:?}"),
        };
        let rename_file = |_: &std::path::Path, _: &std::path::Path| {
            Err(std::io::Error::other("simulated staging failure"))
        };

        let result = super::compress_image_in_place_with_operations(
            &image,
            ImageFormat::Vmdk,
            &mock_vmdk_details(),
            false,
            &execute,
            &|source, size, permissions| create_backup_copy(source, size, permissions),
            &rename_file,
        );

        assert!(
            result
                .expect_err("staging must fail")
                .contains("Could not stage the original")
        );
        assert_eq!(
            fs::read(&image).expect("read untouched original"),
            b"original virtual disk"
        );
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn failed_restoration_keeps_original_in_recovery_location() {
        let root = test_directory("restore-failure");
        let image = root.join("disk.vmdk");
        fs::write(&image, b"original virtual disk").expect("create source image");
        let execute = |args: &[OsString]| match args.first().and_then(|arg| arg.to_str()) {
            Some("info") => Ok(mock_qemu_output(true, MOCK_VMDK_INFO)),
            Some("convert") => {
                fs::copy(&args[args.len() - 2], &args[args.len() - 1])
                    .expect("write simulated converted image");
                Ok(mock_qemu_output(true, b""))
            }
            Some("compare") => Ok(mock_qemu_output(true, b"")),
            command => panic!("unexpected QEMU command: {command:?}"),
        };
        let rename_calls = Arc::new(AtomicUsize::new(0));
        let call_count = Arc::clone(&rename_calls);
        let rename_file = move |source: &std::path::Path, destination: &std::path::Path| {
            let call = call_count.fetch_add(1, Ordering::SeqCst) + 1;
            if call >= 2 {
                return Err(std::io::Error::other("simulated rename failure"));
            }
            fs::rename(source, destination)
        };

        let result = super::compress_image_in_place_with_operations(
            &image,
            ImageFormat::Vmdk,
            &mock_vmdk_details(),
            false,
            &execute,
            &|source, size, permissions| create_backup_copy(source, size, permissions),
            &rename_file,
        );

        let error = result.expect_err("installation and restoration must fail");
        assert!(
            error.contains("automatic restoration failed"),
            "unexpected error: {error}; rename attempts: {}",
            rename_calls.load(Ordering::SeqCst)
        );
        assert!(
            !image.exists(),
            "original path must not contain compressed output"
        );
        let recovery = fs::read_dir(&root)
            .expect("read staging directory")
            .filter_map(Result::ok)
            .map(|entry| entry.path().join("original-image"))
            .find(|candidate| candidate.exists())
            .expect("original must remain at its recovery location");
        assert_eq!(
            fs::read(recovery).expect("read recovery original"),
            b"original virtual disk"
        );
        assert_eq!(rename_calls.load(Ordering::SeqCst), 3);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn maps_formats_to_qemu_names() {
        assert_eq!(qemu_format_name(ImageFormat::Qcow2), "qcow2");
        assert_eq!(qemu_format_name(ImageFormat::Vhd), "vpc");
    }
}
