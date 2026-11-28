//! Read-only compression capabilities for the image's existing format.

use super::discovery::{ImageDetails, ImageFormat};
use std::process::Command;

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
            name: "zlib (deflate)",
            support: SupportLevel::Supported,
            explanation: "QEMU supports compressed QCOW clusters. Compressed data is read-only and rewritten uncompressed when modified.",
        }],
        ImageFormat::Qcow2 => {
            let compatibility = details
                .qcow2
                .as_ref()
                .and_then(|qcow2| qcow2.compatibility.as_deref());
            let mut methods = vec![CompressionMethod {
                name: "zlib (deflate)",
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
    pub sampled_bytes: u64,
    pub compressed_sample_bytes: u64,
    pub estimated_savings_bytes: u64,
    pub estimated_compressed_bytes: u64,
    pub estimated_savings_percent: f64,
}

/// Read-only compression estimate based on representative allocated guest-data samples.
#[derive(Debug, Clone)]
pub struct CompressionEstimate {
    pub data_bytes: u64,
    pub sample_count: usize,
    pub sample_size: u64,
    pub deflate: AlgorithmEstimate,
    pub zstd: Option<AlgorithmEstimate>,
}

#[derive(Debug, Clone, Copy)]
struct DataExtent {
    start: u64,
    length: u64,
}

const COMPRESSION_SAMPLE_SIZE: u64 = 256 * 1024;
const MAX_COMPRESSION_SAMPLES: usize = 4;
const QEMU_DD_BLOCK_SIZE: u64 = 512;

/// Estimate current-format compression from up to 1 MiB of read-only guest-data samples.
///
/// The source image is never written. The estimate extrapolates sampled compressibility
/// across QEMU-reported data extents and is not a prediction of final host file size.
pub fn estimate_current_format_compression(
    path: &std::path::Path,
    format: ImageFormat,
    details: &ImageDetails,
) -> Result<CompressionEstimate, String> {
    let methods = current_format_compression(format, details);
    if !methods
        .iter()
        .any(|method| method.support == SupportLevel::Supported)
    {
        return Err("Native compression is not confirmed for this image format.".to_owned());
    }

    let metadata = std::fs::symlink_metadata(path)
        .map_err(|error| format!("Could not inspect image file: {error}"))?;
    if !metadata.file_type().is_file() {
        return Err("The selected path is no longer a regular file.".to_owned());
    }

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

    let map: serde_json::Value = serde_json::from_slice(&map_output.stdout)
        .map_err(|error| format!("qemu-img map returned invalid JSON: {error}"))?;
    let extents = parse_compression_data_extents(&map);
    let data_bytes = extents
        .iter()
        .map(|extent| extent.length)
        .fold(0_u64, u64::saturating_add);
    let offsets = select_compression_sample_offsets(&extents);
    if offsets.is_empty() {
        return Err("Not enough contiguous allocated guest data for a 256 KiB sample.".to_owned());
    }

    let mut sampled_data = Vec::with_capacity(
        offsets
            .len()
            .saturating_mul(COMPRESSION_SAMPLE_SIZE as usize),
    );
    let zstd_available = format == ImageFormat::Qcow2
        && details
            .qcow2
            .as_ref()
            .and_then(|qcow2| qcow2.compatibility.as_deref())
            .is_some_and(|compatibility| compatibility != "0.10");

    for offset in &offsets {
        let sample = read_guest_sample(path, *offset)?;
        sampled_data.extend_from_slice(&sample);
    }

    let sampled_bytes = sampled_data.len() as u64;
    let deflate_compressed =
        compress_sample_with_program("gzip", &["-n", "-c"], &sampled_data)?.min(sampled_bytes);
    let zstd_compressed = if zstd_available {
        match compress_sample_with_program("zstd", &["-q", "-c"], &sampled_data) {
            Ok(size) => Some(size.min(sampled_bytes)),
            Err(error) if error.starts_with("Compression utility not found:") => None,
            Err(error) => return Err(error),
        }
    } else {
        None
    };

    let deflate = build_algorithm_estimate(
        "DEFLATE (gzip proxy)",
        sampled_bytes,
        deflate_compressed,
        data_bytes,
    );
    let zstd = zstd_compressed.map(|compressed| {
        build_algorithm_estimate("Zstandard", sampled_bytes, compressed, data_bytes)
    });

    Ok(CompressionEstimate {
        data_bytes,
        sample_count: offsets.len(),
        sample_size: COMPRESSION_SAMPLE_SIZE,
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
        .filter(|extent| extent.length >= COMPRESSION_SAMPLE_SIZE)
        .collect()
}

fn select_compression_sample_offsets(extents: &[DataExtent]) -> Vec<u64> {
    let windows: Vec<(DataExtent, u64, u64)> = extents
        .iter()
        .filter_map(|extent| {
            let count = extent.length / COMPRESSION_SAMPLE_SIZE;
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
                    .then(|| extent.start + (global_index - start) * COMPRESSION_SAMPLE_SIZE)
            })
        })
        .collect()
}

fn qemu_dd_read_parameters(offset: u64, sample_size: u64) -> Result<(u64, u64, u64, u64), String> {
    let skip_blocks = offset / QEMU_DD_BLOCK_SIZE;
    let leading_bytes = offset % QEMU_DD_BLOCK_SIZE;
    let bytes_to_read = leading_bytes
        .checked_add(sample_size)
        .ok_or_else(|| "Guest-data sample size overflowed.".to_owned())?;
    let read_blocks = bytes_to_read.div_ceil(QEMU_DD_BLOCK_SIZE);
    let count = read_blocks;
    let read_size = read_blocks
        .checked_mul(QEMU_DD_BLOCK_SIZE)
        .ok_or_else(|| "Guest-data sample read size overflowed.".to_owned())?;

    Ok((skip_blocks, count, leading_bytes, read_size))
}

fn read_guest_sample(path: &std::path::Path, offset: u64) -> Result<Vec<u8>, String> {
    let temporary_directory = TemporarySampleDirectory::create()?;
    let sample_path = temporary_directory.0.join("sample.bin");
    let (skip_blocks, count, leading_bytes, read_size) =
        qemu_dd_read_parameters(offset, COMPRESSION_SAMPLE_SIZE)?;

    let output = Command::new("qemu-img")
        .arg("dd")
        .arg(format!("bs={QEMU_DD_BLOCK_SIZE}"))
        .arg(format!("count={count}"))
        .arg(format!("skip={skip_blocks}"))
        .arg(format!("if={}", path.display()))
        .arg(format!("of={}", sample_path.display()))
        .output()
        .map_err(|error| format!("Could not start qemu-img dd: {error}"))?;
    if !output.status.success() {
        return Err(format!(
            "Could not read guest-data sample at byte {offset}: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }

    let sample = std::fs::read(&sample_path)
        .map_err(|error| format!("Could not read temporary guest-data sample: {error}"))?;
    if sample.len() as u64 != read_size {
        return Err(format!(
            "qemu-img dd returned an incomplete sample at byte {offset} ({} of {} bytes).",
            sample.len(),
            read_size
        ));
    }

    let start = leading_bytes as usize;
    let end = start + COMPRESSION_SAMPLE_SIZE as usize;
    Ok(sample[start..end].to_vec())
}

struct TemporarySampleDirectory(std::path::PathBuf);

impl TemporarySampleDirectory {
    fn create() -> Result<Self, String> {
        use std::os::unix::fs::DirBuilderExt;
        use std::sync::atomic::{AtomicU64, Ordering};

        static NEXT_ID: AtomicU64 = AtomicU64::new(0);
        let base = std::env::temp_dir();

        for _ in 0..32 {
            let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
            let path = base.join(format!(
                "boxes-image-optimizer-sample-{}-{id}",
                std::process::id()
            ));
            let mut builder = std::fs::DirBuilder::new();
            builder.mode(0o700);
            match builder.create(&path) {
                Ok(()) => return Ok(Self(path)),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(error) => {
                    return Err(format!(
                        "Could not create private sample directory: {error}"
                    ));
                }
            }
        }

        Err("Could not allocate a unique temporary sample directory.".to_owned())
    }
}

impl Drop for TemporarySampleDirectory {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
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
    data_bytes: u64,
) -> AlgorithmEstimate {
    let compressed_sample_bytes = compressed_sample_bytes.min(sampled_bytes);
    let estimated_savings_bytes = if sampled_bytes == 0 {
        0
    } else {
        ((data_bytes as u128 * (sampled_bytes - compressed_sample_bytes) as u128)
            / sampled_bytes as u128) as u64
    };
    let estimated_savings_percent = if data_bytes == 0 {
        0.0
    } else {
        estimated_savings_bytes as f64 / data_bytes as f64 * 100.0
    };
    AlgorithmEstimate {
        algorithm,
        sampled_bytes,
        compressed_sample_bytes,
        estimated_savings_bytes,
        estimated_compressed_bytes: data_bytes.saturating_sub(estimated_savings_bytes),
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
        let offsets = super::select_compression_sample_offsets(&extents);
        assert_eq!(offsets.len(), super::MAX_COMPRESSION_SAMPLES);
        assert_eq!(
            offsets,
            vec![
                0,
                2 * super::COMPRESSION_SAMPLE_SIZE,
                10 * super::COMPRESSION_SAMPLE_SIZE,
                13 * super::COMPRESSION_SAMPLE_SIZE,
            ]
        );
    }

    #[test]
    fn qemu_dd_uses_sector_sized_reads_and_preserves_unaligned_offsets() {
        let (skip, count, leading, read_size) =
            super::qemu_dd_read_parameters(2_832_662_528, super::COMPRESSION_SAMPLE_SIZE)
                .expect("valid qemu dd parameters");
        assert_eq!(skip, 5_532_544);
        assert_eq!(count, 512);
        assert_eq!(leading, 0);
        assert_eq!(read_size, super::COMPRESSION_SAMPLE_SIZE);

        let (skip, count, leading, read_size) =
            super::qemu_dd_read_parameters(513, super::COMPRESSION_SAMPLE_SIZE)
                .expect("valid unaligned qemu dd parameters");
        assert_eq!(skip, 1);
        assert_eq!(count, 513);
        assert_eq!(leading, 1);
        assert_eq!(read_size, 513 * super::QEMU_DD_BLOCK_SIZE);
    }

    #[test]
    fn calculates_sampled_savings_without_exceeding_data_size() {
        let estimate = super::build_algorithm_estimate("test", 100, 40, 1_000);
        assert_eq!(estimate.estimated_savings_bytes, 600);
        assert_eq!(estimate.estimated_compressed_bytes, 400);
        assert_eq!(estimate.estimated_savings_percent, 60.0);

        let incompressible = super::build_algorithm_estimate("test", 100, 120, 1_000);
        assert_eq!(incompressible.estimated_savings_bytes, 0);
        assert_eq!(incompressible.estimated_compressed_bytes, 1_000);
        assert_eq!(incompressible.estimated_savings_percent, 0.0);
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
