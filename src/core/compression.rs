//! Read-only compression capabilities for the image's existing format.

use super::discovery::{ImageDetails, ImageFormat};
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::process::Command;
use std::time::Instant;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SupportLevel {
    Supported,
    Conditional,
    Unsupported,
}

impl SupportLevel {
    pub fn label(self) -> &'static str {
        match self {
            Self::Supported => "Supported",
            Self::Conditional => "Conditional",
            Self::Unsupported => "Not supported",
        }
    }

    pub fn css_class(self) -> &'static str {
        match self {
            Self::Supported => "success",
            Self::Conditional => "warning",
            Self::Unsupported => "dim-label",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CompressionMethod {
    pub name: &'static str,
    pub support: SupportLevel,
    pub explanation: &'static str,
}

/// Describe compression options without proposing a conversion to another format.
/// This is capability information only; it does not estimate savings.
pub fn current_format_compression(
    format: ImageFormat,
    details: &ImageDetails,
) -> Vec<CompressionMethod> {
    match format {
        ImageFormat::Qcow => vec![CompressionMethod {
            name: "zlib",
            support: SupportLevel::Supported,
            explanation: "QEMU supports compressed QCOW clusters. Compressed data is read-only and rewritten uncompressed when modified.",
        }],
        ImageFormat::Qcow2 => {
            let compatibility = details
                .qcow2
                .as_ref()
                .and_then(|qcow2| qcow2.compatibility.as_deref());
            let mut methods = vec![CompressionMethod {
                name: "zlib",
                support: SupportLevel::Supported,
                explanation: "Supported for QCOW2 images, including compatibility level 0.10. Compressed clusters are read-only.",
            }];
            let zstd_support = match compatibility {
                Some("0.10") => SupportLevel::Unsupported,
                Some(_) => SupportLevel::Supported,
                None => SupportLevel::Conditional,
            };
            methods.push(CompressionMethod {
                name: "zstd",
                support: zstd_support,
                explanation: match zstd_support {
                    SupportLevel::Supported => "Supported with QCOW2 compatibility level 1.1.",
                    SupportLevel::Conditional => "Requires a compatible QCOW2 version (1.1) and QEMU support; compatibility metadata is unavailable.",
                    SupportLevel::Unsupported => "Not available with QCOW2 compatibility level 0.10; use zlib instead.",
                },
            });
            methods
        }
        ImageFormat::Vmdk => {
            let create_type = details
                .vmdk
                .as_ref()
                .and_then(|vmdk| vmdk.create_type.as_deref());
            let is_stream_optimized =
                create_type.is_some_and(|value| value.eq_ignore_ascii_case("streamOptimized"));
            vec![CompressionMethod {
                name: "Deflate (streamOptimized)",
                support: if is_stream_optimized {
                    SupportLevel::Supported
                } else {
                    SupportLevel::Conditional
                },
                explanation: if is_stream_optimized {
                    "The detected VMDK subformat is streamOptimized, which supports compressed output."
                } else {
                    "QEMU compression is available only for the streamOptimized VMDK subformat. The current subformat is not confirmed as streamOptimized; no conversion is performed."
                },
            }]
        }
        ImageFormat::Raw | ImageFormat::Vdi | ImageFormat::Vhd | ImageFormat::Vhdx => {
            vec![CompressionMethod {
                name: "Native compression",
                support: SupportLevel::Unsupported,
                explanation: "QEMU does not provide native compressed output for this format. Sparse allocation/compaction is a separate space-reclamation operation, not data compression.",
            }]
        }
    }
}

/// A sampled compression result for one algorithm.
#[derive(Debug, Clone)]
pub struct AlgorithmEstimate {
    pub algorithm: &'static str,
    pub estimated_final_file_bytes: u64,
    pub estimated_savings_percent: f64,
}

/// Read-only estimate of final file size and overall compression rate.
/// Filesystem identity used to decide whether a sampled estimate is still reusable.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImageFingerprint {
    device: u64,
    inode: u64,
    file_size: u64,
    modified_seconds: i64,
    modified_nanoseconds: i64,
    changed_seconds: i64,
    changed_nanoseconds: i64,
}

impl ImageFingerprint {
    pub fn from_path(path: &Path) -> Result<Self, String> {
        let metadata = std::fs::symlink_metadata(path)
            .map_err(|error| format!("Could not inspect image file: {error}"))?;
        if !metadata.file_type().is_file() {
            return Err("The selected path is no longer a regular file.".to_owned());
        }
        Ok(Self::from_metadata(&metadata))
    }

    pub fn from_metadata(metadata: &std::fs::Metadata) -> Self {
        Self {
            device: metadata.dev(),
            inode: metadata.ino(),
            file_size: metadata.len(),
            modified_seconds: metadata.mtime(),
            modified_nanoseconds: metadata.mtime_nsec(),
            changed_seconds: metadata.ctime(),
            changed_nanoseconds: metadata.ctime_nsec(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct CompressionEstimate {
    pub original_file_bytes: u64,
    pub data_bytes: u64,
    pub sample_count: usize,
    pub sample_size: u64,
    pub preallocated_bytes: u64,
    pub stage_timings: Vec<String>,
    pub deflate: AlgorithmEstimate,
    pub zstd: Option<AlgorithmEstimate>,
}

#[derive(Debug, Clone, Copy)]
struct DataExtent {
    start: u64,
    length: u64,
}

const COMPRESSION_SAMPLE_SIZE: u64 = 256 * 1024;
const MAX_COMPRESSION_SAMPLES: usize = 64;

/// Estimate final file size and overall reduction from read-only guest-data samples.
///
/// QCOW/QCOW2 samples use the image's cluster size and are compressed independently,
/// matching the per-cluster compression boundary more closely. QEMU's required
/// output size remains a conservative baseline. The sampled compression ratio is
/// applied to all allocated logical data, including already-compressed source extents.
/// This remains an estimate, not a guarantee.
pub fn estimate_current_format_compression(
    path: &std::path::Path,
    format: ImageFormat,
    details: &ImageDetails,
) -> Result<CompressionEstimate, String> {
    let total_started = Instant::now();
    let mut stage_timings = Vec::new();
    let methods = current_format_compression(format, details);
    if !methods
        .iter()
        .any(|method| method.support == SupportLevel::Supported)
    {
        return Err("Native compression is not confirmed for this image format.".to_owned());
    }

    let metadata_started = Instant::now();
    let metadata = std::fs::symlink_metadata(path)
        .map_err(|error| format!("Could not inspect image file: {error}"))?;
    stage_timings.push(format!(
        "Image metadata inspection: {:.3} s",
        metadata_started.elapsed().as_secs_f64()
    ));
    if !metadata.file_type().is_file() {
        return Err("The selected path is no longer a regular file.".to_owned());
    }

    let map_started = Instant::now();
    let map_output = Command::new("qemu-img")
        .arg("map")
        .arg("--output=json")
        .arg(path)
        .output()
        .map_err(|error| format!("Could not start qemu-img map: {error}"))?;
    if !map_output.status.success() {
        return Err(format!(
            "qemu-img map failed: {}",
            String::from_utf8_lossy(&map_output.stderr).trim()
        ));
    }

    stage_timings.push(format!(
        "QEMU allocation map: {:.3} s",
        map_started.elapsed().as_secs_f64()
    ));
    let parse_started = Instant::now();
    let original_file_bytes = metadata.len();
    let map: serde_json::Value = serde_json::from_slice(&map_output.stdout)
        .map_err(|error| format!("qemu-img map returned invalid JSON: {error}"))?;
    let extents = parse_compression_data_extents(&map);
    let preallocated_bytes = estimate_preallocated_bytes(&map);
    let data_bytes = extents
        .iter()
        .map(|extent| extent.length)
        .fold(0_u64, u64::saturating_add);
    stage_timings.push(format!(
        "Allocation map parsing: {:.3} s",
        parse_started.elapsed().as_secs_f64()
    ));
    let measure_started = Instant::now();
    let required_bytes = measure_required_output_bytes(path, format, details)?;
    stage_timings.push(format!(
        "QEMU output-size baseline: {:.3} s",
        measure_started.elapsed().as_secs_f64()
    ));
    let sampling_started = Instant::now();
    let sample_size = compression_sample_size(path, format)?;
    let offsets = select_compression_sample_offsets(&extents, sample_size);
    stage_timings.push(format!(
        "Sample selection: {:.3} s ({} samples, {} each)",
        sampling_started.elapsed().as_secs_f64(),
        offsets.len(),
        sample_size
    ));
    if offsets.is_empty() {
        return Err(
            "Not enough contiguous allocated guest data for one compression sample.".to_owned(),
        );
    }

    let mut samples = Vec::with_capacity(offsets.len());
    let zstd_available = format == ImageFormat::Qcow2
        && details
            .qcow2
            .as_ref()
            .and_then(|qcow2| qcow2.compatibility.as_deref())
            .is_some_and(|compatibility| compatibility != "0.10");

    let reading_started = Instant::now();
    for offset in &offsets {
        samples.push(read_guest_sample(path, *offset, sample_size)?);
    }
    stage_timings.push(format!(
        "Guest sample reads: {:.3} s",
        reading_started.elapsed().as_secs_f64()
    ));

    let sampled_bytes = (samples.len() as u64).saturating_mul(sample_size);
    let deflate_started = Instant::now();
    let deflate_compressed =
        compress_samples_independently("gzip", &["-n", "-c"], &samples)?.min(sampled_bytes);
    stage_timings.push(format!(
        "zlib sample compression: {:.3} s",
        deflate_started.elapsed().as_secs_f64()
    ));
    let zstd_started = Instant::now();
    let zstd_compressed = if zstd_available {
        match compress_samples_independently("zstd", &["-q", "-c"], &samples) {
            Ok(size) => Some(size.min(sampled_bytes)),
            Err(error) if error.starts_with("Compression utility not found:") => None,
            Err(error) => return Err(error),
        }
    } else {
        None
    };
    if zstd_available {
        stage_timings.push(format!(
            "zstd sample compression: {:.3} s",
            zstd_started.elapsed().as_secs_f64()
        ));
    }

    let calculation_started = Instant::now();
    let deflate = build_algorithm_estimate(
        "zlib",
        sampled_bytes,
        deflate_compressed,
        data_bytes,
        required_bytes,
        original_file_bytes,
    );
    let zstd = zstd_compressed.map(|compressed| {
        build_algorithm_estimate(
            "zstd",
            sampled_bytes,
            compressed,
            data_bytes,
            required_bytes,
            original_file_bytes,
        )
    });

    Ok(CompressionEstimate {
        original_file_bytes,
        data_bytes,
        sample_count: offsets.len(),
        sample_size,
        preallocated_bytes,
        stage_timings: {
            stage_timings.push(format!(
                "Estimate calculation: {:.3} s",
                calculation_started.elapsed().as_secs_f64()
            ));
            stage_timings.push(format!(
                "Total estimate analysis: {:.3} s",
                total_started.elapsed().as_secs_f64()
            ));
            stage_timings
        },
        deflate,
        zstd,
    })
}

fn parse_compression_data_extents(map: &serde_json::Value) -> Vec<DataExtent> {
    map.as_array()
        .into_iter()
        .flatten()
        .filter_map(|extent| {
            if extent.get("data").and_then(serde_json::Value::as_bool) != Some(true)
                || extent.get("zero").and_then(serde_json::Value::as_bool) == Some(true)
            {
                return None;
            }
            Some(DataExtent {
                start: extent.get("start")?.as_u64()?,
                length: extent.get("length")?.as_u64()?,
            })
        })
        .collect()
}

/// Count sectors QEMU reports as preallocated but not yet in use. Such extents
/// have `data=false` and an `offset`; unallocated extents have no offset.
fn estimate_preallocated_bytes(map: &serde_json::Value) -> u64 {
    map.as_array()
        .into_iter()
        .flatten()
        .filter(|extent| {
            extent.get("data").and_then(serde_json::Value::as_bool) == Some(false)
                && extent
                    .get("offset")
                    .and_then(serde_json::Value::as_u64)
                    .is_some()
        })
        .filter_map(|extent| extent.get("length").and_then(serde_json::Value::as_u64))
        .fold(0_u64, u64::saturating_add)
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

/// Use QCOW's actual cluster size as the independent sampling/compression unit.
/// Other supported formats retain the generic 256 KiB sample size.
fn compression_sample_size(path: &std::path::Path, format: ImageFormat) -> Result<u64, String> {
    if !matches!(format, ImageFormat::Qcow | ImageFormat::Qcow2) {
        return Ok(COMPRESSION_SAMPLE_SIZE);
    }

    let output = Command::new("qemu-img")
        .arg("info")
        .arg("--output=json")
        .arg(path)
        .output()
        .map_err(|error| format!("Could not start qemu-img info for cluster size: {error}"))?;
    if !output.status.success() {
        return Err(format!(
            "Could not determine QCOW cluster size: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }

    let info: serde_json::Value = serde_json::from_slice(&output.stdout)
        .map_err(|error| format!("qemu-img info returned invalid JSON: {error}"))?;
    let cluster_size = info
        .get("cluster-size")
        .and_then(serde_json::Value::as_u64)
        .filter(|size| size.is_power_of_two() && (512..=2 * 1024 * 1024).contains(size))
        .ok_or_else(|| "QEMU did not report a valid QCOW cluster size.".to_owned())?;
    Ok(cluster_size)
}

/// Ask QEMU for a conservative output-size baseline using the destination options
/// used by conversion. `measure` does not model `convert -c`; sampled savings are
/// applied separately to the logical data extents.
fn measure_required_output_bytes(
    path: &std::path::Path,
    format: ImageFormat,
    details: &ImageDetails,
) -> Result<u64, String> {
    let mut command = Command::new("qemu-img");
    command
        .arg("measure")
        .arg("--output=json")
        .arg("-f")
        .arg(qemu_format_name(format))
        .arg("-O")
        .arg(qemu_format_name(format));

    match format {
        ImageFormat::Qcow | ImageFormat::Qcow2 => {
            let compatibility = details
                .qcow2
                .as_ref()
                .and_then(|qcow2| qcow2.compatibility.as_deref())
                .unwrap_or("1.1");
            command
                .arg("-o")
                .arg(format!("compat={compatibility},compression_type=zlib"));
        }
        ImageFormat::Vmdk => {
            command.arg("-o").arg("subformat=streamOptimized");
        }
        _ => {}
    }

    let output = command.arg(path).output().map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            "Required QEMU utility not found: qemu-img".to_owned()
        } else {
            format!("Could not start qemu-img measure: {error}")
        }
    })?;
    if !output.status.success() {
        return Err(format!(
            "qemu-img measure failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }

    let measured: serde_json::Value = serde_json::from_slice(&output.stdout)
        .map_err(|error| format!("qemu-img measure returned invalid JSON: {error}"))?;
    measured
        .get("required")
        .and_then(serde_json::Value::as_u64)
        .ok_or_else(|| "qemu-img measure did not return a required output size.".to_owned())
}

fn select_compression_sample_offsets(extents: &[DataExtent], sample_size: u64) -> Vec<u64> {
    let windows: Vec<(DataExtent, u64, u64)> = extents
        .iter()
        .filter_map(|extent| {
            let count = extent.length / sample_size;
            (count > 0).then_some((*extent, count, 0))
        })
        .scan(0_u64, |total, (extent, count, _)| {
            let start_index = *total;
            *total = total.saturating_add(count);
            Some((extent, count, start_index))
        })
        .collect();
    let total_windows = windows
        .last()
        .map(|(_, count, start)| start.saturating_add(*count))
        .unwrap_or(0);
    if total_windows == 0 {
        return Vec::new();
    }

    let sample_count = (total_windows as usize).min(MAX_COMPRESSION_SAMPLES);
    (0..sample_count)
        .filter_map(|sample_index| {
            let global_index = if sample_count == 1 {
                total_windows / 2
            } else {
                ((sample_index as u128 * (total_windows - 1) as u128) / (sample_count - 1) as u128)
                    as u64
            };
            windows.iter().find_map(|(extent, count, start)| {
                let end = start.saturating_add(*count);
                (global_index >= *start && global_index < end)
                    .then(|| extent.start + (global_index - start) * sample_size)
            })
        })
        .collect()
}

fn read_guest_sample(
    path: &std::path::Path,
    offset: u64,
    sample_size: u64,
) -> Result<Vec<u8>, String> {
    let command = format!("read -v {offset} {sample_size}");
    let output = Command::new("qemu-io")
        .arg("-r")
        .arg("-c")
        .arg(&command)
        .arg(path)
        .output()
        .map_err(|error| {
            if error.kind() == std::io::ErrorKind::NotFound {
                "Required QEMU utility not found: qemu-io".to_owned()
            } else {
                format!("Could not start qemu-io: {error}")
            }
        })?;

    if !output.status.success() {
        return Err(format!(
            "Could not read guest-data sample at byte {offset}: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }

    let sample = parse_qemu_io_hexdump(&output.stdout)?;
    if sample.len() != sample_size as usize {
        return Err(format!(
            "qemu-io returned an incomplete sample at byte {offset} ({} of {} bytes).",
            sample.len(),
            sample_size
        ));
    }
    Ok(sample)
}

fn parse_qemu_io_hexdump(output: &[u8]) -> Result<Vec<u8>, String> {
    let text = std::str::from_utf8(output)
        .map_err(|_| "qemu-io returned non-UTF-8 hexdump output.".to_owned())?;
    let mut bytes = Vec::new();

    for line in text.lines() {
        let Some((_line_offset, hex_columns)) = line.split_once(':') else {
            continue;
        };

        for token in hex_columns.split_whitespace() {
            if token.len() != 2 || !token.bytes().all(|byte| byte.is_ascii_hexdigit()) {
                break;
            }
            let value = u8::from_str_radix(token, 16)
                .map_err(|_| "Could not parse qemu-io hexdump output.".to_owned())?;
            bytes.push(value);
        }
    }

    if bytes.is_empty() {
        return Err("qemu-io did not return any readable sample data.".to_owned());
    }
    Ok(bytes)
}

/// Compress each sampled cluster as a separate stream so matches cannot cross
/// cluster boundaries and artificially improve the estimated compression ratio.
fn compress_samples_independently(
    program: &str,
    arguments: &[&str],
    samples: &[Vec<u8>],
) -> Result<u64, String> {
    samples.iter().try_fold(0_u64, |total, sample| {
        let compressed = compress_sample_with_program(program, arguments, sample)?;
        Ok(total.saturating_add(compressed))
    })
}

fn compress_sample_with_program(
    program: &str,
    arguments: &[&str],
    sample: &[u8],
) -> Result<u64, String> {
    use std::io::{self, Write};
    use std::process::Stdio;

    let mut child = Command::new(program)
        .args(arguments)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|error| {
            if error.kind() == std::io::ErrorKind::NotFound {
                format!("Compression utility not found: {program}")
            } else {
                format!("Could not start {program}: {error}")
            }
        })?;

    let mut stdout = child
        .stdout
        .take()
        .ok_or_else(|| format!("{program} did not expose its output stream"))?;
    let reader = std::thread::spawn(move || io::copy(&mut stdout, &mut io::sink()));
    let write_result = child
        .stdin
        .take()
        .ok_or_else(|| format!("{program} did not expose its input stream"))?
        .write_all(sample);
    let status = child
        .wait()
        .map_err(|error| format!("Could not wait for {program}: {error}"))?;
    let compressed_bytes = reader
        .join()
        .map_err(|_| format!("{program} output reader failed"))?
        .map_err(|error| format!("Could not read {program} output: {error}"))?;
    write_result.map_err(|error| format!("Could not send sample to {program}: {error}"))?;
    if !status.success() {
        return Err(format!("{program} could not compress the sample."));
    }
    Ok(compressed_bytes)
}

fn build_algorithm_estimate(
    algorithm: &'static str,
    sampled_bytes: u64,
    compressed_sample_bytes: u64,
    logical_data_bytes: u64,
    required_output_bytes: u64,
    original_file_bytes: u64,
) -> AlgorithmEstimate {
    let compressed_sample_bytes = compressed_sample_bytes.min(sampled_bytes);
    let estimated_payload_savings = if sampled_bytes == 0 {
        0
    } else {
        ((logical_data_bytes as u128 * (sampled_bytes - compressed_sample_bytes) as u128)
            / sampled_bytes as u128) as u64
    };
    let estimated_final_file_bytes =
        required_output_bytes.saturating_sub(estimated_payload_savings);
    let estimated_savings_percent = if original_file_bytes == 0 {
        0.0
    } else {
        (original_file_bytes as f64 - estimated_final_file_bytes as f64)
            / original_file_bytes as f64
            * 100.0
    };
    AlgorithmEstimate {
        algorithm,
        estimated_final_file_bytes,
        estimated_savings_percent,
    }
}

#[cfg(test)]
mod tests {
    use super::{SupportLevel, current_format_compression};
    use crate::core::discovery::{ImageDetails, ImageFormat, Qcow2Details, VmdkDetails};

    #[test]
    fn reports_qcow2_algorithms_based_on_compatibility() {
        let legacy = ImageDetails {
            qcow2: Some(Qcow2Details {
                compatibility: Some("0.10".to_owned()),
                ..Default::default()
            }),
            ..Default::default()
        };
        let methods = current_format_compression(ImageFormat::Qcow2, &legacy);
        assert_eq!(methods[0].support, SupportLevel::Supported);
        assert_eq!(methods[1].support, SupportLevel::Unsupported);

        let modern = ImageDetails {
            qcow2: Some(Qcow2Details {
                compatibility: Some("1.1".to_owned()),
                ..Default::default()
            }),
            ..Default::default()
        };
        let methods = current_format_compression(ImageFormat::Qcow2, &modern);
        assert_eq!(methods[1].support, SupportLevel::Supported);
    }

    #[test]
    fn reports_vmdk_compression_only_for_stream_optimized() {
        let stream_optimized = ImageDetails {
            vmdk: Some(VmdkDetails {
                create_type: Some("streamOptimized".to_owned()),
            }),
            ..Default::default()
        };
        assert_eq!(
            current_format_compression(ImageFormat::Vmdk, &stream_optimized)[0].support,
            SupportLevel::Supported
        );

        assert_eq!(
            current_format_compression(ImageFormat::Vmdk, &ImageDetails::default())[0].support,
            SupportLevel::Conditional
        );
    }

    #[test]
    fn includes_already_compressed_logical_data_but_excludes_zero_extents() {
        let map = serde_json::json!([
            {"start": 0, "length": 262144, "data": true},
            {"start": 262144, "length": 262144, "data": true, "compressed": true},
            {"start": 524288, "length": 262144, "data": true, "zero": true}
        ]);
        let extents = super::parse_compression_data_extents(&map);
        assert_eq!(extents.len(), 2);
        assert_eq!(extents[0].start, 0);
        assert_eq!(extents[0].length, 262144);
        assert_eq!(extents[1].start, 262144);
        assert_eq!(extents[1].length, 262144);
    }

    #[test]
    fn selects_evenly_distributed_sample_offsets() {
        let extents = [
            super::DataExtent {
                start: 0,
                length: 4 * super::COMPRESSION_SAMPLE_SIZE,
            },
            super::DataExtent {
                start: 10 * super::COMPRESSION_SAMPLE_SIZE,
                length: 4 * super::COMPRESSION_SAMPLE_SIZE,
            },
        ];
        let offsets =
            super::select_compression_sample_offsets(&extents, super::COMPRESSION_SAMPLE_SIZE);
        assert_eq!(offsets.len(), 8);
        assert_eq!(
            offsets,
            vec![
                0,
                super::COMPRESSION_SAMPLE_SIZE,
                2 * super::COMPRESSION_SAMPLE_SIZE,
                3 * super::COMPRESSION_SAMPLE_SIZE,
                10 * super::COMPRESSION_SAMPLE_SIZE,
                11 * super::COMPRESSION_SAMPLE_SIZE,
                12 * super::COMPRESSION_SAMPLE_SIZE,
                13 * super::COMPRESSION_SAMPLE_SIZE,
            ]
        );
    }

    #[test]
    fn includes_small_data_extents_in_the_estimation_weight() {
        let map = serde_json::json!([
            {"start": 0, "length": 128 * 1024, "data": true},
            {"start": 128 * 1024, "length": 256 * 1024, "data": true}
        ]);
        let extents = super::parse_compression_data_extents(&map);
        let total_data_bytes = extents.iter().map(|extent| extent.length).sum::<u64>();
        assert_eq!(total_data_bytes, 384 * 1024);
        assert_eq!(
            super::select_compression_sample_offsets(&extents, super::COMPRESSION_SAMPLE_SIZE)
                .len(),
            1
        );
    }

    #[test]
    fn caps_sampling_at_sixty_four_evenly_distributed_windows() {
        let extents = [super::DataExtent {
            start: 0,
            length: 128 * super::COMPRESSION_SAMPLE_SIZE,
        }];
        let offsets =
            super::select_compression_sample_offsets(&extents, super::COMPRESSION_SAMPLE_SIZE);
        assert_eq!(offsets.len(), 64);
        assert_eq!(offsets.first(), Some(&0));
        assert_eq!(
            offsets.last(),
            Some(&(127 * super::COMPRESSION_SAMPLE_SIZE))
        );
        assert!(offsets.windows(2).all(|pair| pair[0] < pair[1]));
    }

    #[test]
    fn counts_only_preallocated_extents_with_a_file_offset() {
        let map = serde_json::json!([
            {"start": 0, "length": 4096, "data": false, "offset": 8192},
            {"start": 4096, "length": 8192, "data": false},
            {"start": 12288, "length": 16384, "data": true, "offset": 32768}
        ]);
        assert_eq!(super::estimate_preallocated_bytes(&map), 4096);
    }

    #[test]
    fn parses_qemu_io_hexdump_bytes() {
        let output = b"00000000: 00 01 02 03 04 05 06 07 08 09 0a 0b 0c 0d 0e 0f ................\n00000010: 10 11 12 13 14 15 16 17 18 19 1a 1b 1c 1d 1e 1f ................\nread 32/32 bytes at offset 0\n";
        let bytes = super::parse_qemu_io_hexdump(output).expect("valid qemu-io hexdump");
        assert_eq!(bytes, (0_u8..32).collect::<Vec<_>>());
    }

    #[test]
    fn estimates_final_file_size_and_overall_compression_rate() {
        let estimate = super::build_algorithm_estimate("test", 100, 40, 1_000, 2_000, 2_000);
        // The sampled 60% payload reduction applies to 1,000 logical data
        // bytes, reducing the 2,000-byte QEMU baseline by 600 bytes.
        assert_eq!(estimate.estimated_final_file_bytes, 1_400);
        assert_eq!(estimate.estimated_savings_percent, 30.0);

        let incompressible = super::build_algorithm_estimate("test", 100, 120, 1_000, 2_000, 2_000);
        assert_eq!(incompressible.estimated_final_file_bytes, 2_000);
        assert_eq!(incompressible.estimated_savings_percent, 0.0);

        let smaller_than_original =
            super::build_algorithm_estimate("test", 100, 0, 5_000, 2_000, 2_000);
        assert_eq!(smaller_than_original.estimated_final_file_bytes, 0);
        assert_eq!(smaller_than_original.estimated_savings_percent, 100.0);

        let larger_than_original =
            super::build_algorithm_estimate("test", 100, 100, 1_000, 2_500, 2_000);
        assert_eq!(larger_than_original.estimated_final_file_bytes, 2_500);
        assert_eq!(larger_than_original.estimated_savings_percent, -25.0);
    }

    #[test]
    fn image_fingerprint_detects_same_size_content_rewrites() {
        let path = std::env::temp_dir().join(format!(
            "boxes-image-optimizer-fingerprint-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock after epoch")
                .as_nanos()
        ));
        std::fs::write(&path, b"original-data").expect("write original image");
        let original = super::ImageFingerprint::from_path(&path).expect("fingerprint original");
        std::fs::write(&path, b"changed-data!").expect("rewrite image with same length");
        let changed = super::ImageFingerprint::from_path(&path).expect("fingerprint changed");
        assert_ne!(original, changed);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn identifies_formats_without_native_compression() {
        for format in [
            ImageFormat::Raw,
            ImageFormat::Vdi,
            ImageFormat::Vhd,
            ImageFormat::Vhdx,
        ] {
            assert_eq!(
                current_format_compression(format, &ImageDetails::default())[0].support,
                SupportLevel::Unsupported
            );
        }
    }
}
