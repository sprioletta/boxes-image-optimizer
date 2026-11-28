//! Read-only compression capabilities for the image's existing format.

use super::discovery::{ImageDetails, ImageFormat};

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
