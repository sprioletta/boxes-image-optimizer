//! Read-only parsing of libvirt domain XML for GNOME Boxes discovery.
//!
//! This module deliberately does not connect to libvirt or inspect disk files.
//! It converts a domain XML snapshot into a conservative, testable inventory
//! model. A disk is only a declared QCOW2 candidate when Boxes provenance,
//! file-backed storage, disk device type and the libvirt driver format agree.

use roxmltree::{Document, Node};
use serde::Serialize;
use std::path::Path;

/// Current GNOME Boxes custom-metadata namespace.
pub const BOXES_METADATA_NAMESPACE: &str = "https://wiki.gnome.org/Apps/Boxes";

/// Legacy GNOME Boxes custom-metadata namespace retained for compatibility.
pub const BOXES_LEGACY_METADATA_NAMESPACE: &str = "http://live.gnome.org/Boxes/";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum BoxesProvenance {
    CurrentNamespace,
    LegacyNamespace,
    Unverified,
}

impl BoxesProvenance {
    pub fn is_verified(self) -> bool {
        !matches!(self, Self::Unverified)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum DiskSourceType {
    File,
    Block,
    Network,
    Volume,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum DiskDeviceType {
    Disk,
    Cdrom,
    Floppy,
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum DiskSupport {
    /// Declared by libvirt as a writable, file-backed QCOW2 disk.
    /// QEMU header inspection and worker safety checks are still required.
    DeclaredQcow2Candidate,
    ReadOnly,
    NotADisk,
    NotFileBacked,
    FormatNotDeclaredQcow2,
    MissingSource,
    InvalidSourcePath,
}

/// One disk attachment exactly as declared by a libvirt domain XML snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DiskAttachment {
    pub source_type: DiskSourceType,
    pub source: Option<String>,
    pub device_type: DiskDeviceType,
    pub target_device: Option<String>,
    pub target_bus: Option<String>,
    pub driver_format: Option<String>,
    pub read_only: bool,
}

impl DiskAttachment {
    pub fn support(&self) -> DiskSupport {
        if self.device_type != DiskDeviceType::Disk {
            return DiskSupport::NotADisk;
        }
        if self.read_only {
            return DiskSupport::ReadOnly;
        }
        let Some(source) = self
            .source
            .as_deref()
            .filter(|value| !value.trim().is_empty())
        else {
            return DiskSupport::MissingSource;
        };
        if self.source_type != DiskSourceType::File {
            return DiskSupport::NotFileBacked;
        }
        if !Path::new(source).is_absolute() {
            return DiskSupport::InvalidSourcePath;
        }
        if !self
            .driver_format
            .as_deref()
            .is_some_and(|format| format.eq_ignore_ascii_case("qcow2"))
        {
            return DiskSupport::FormatNotDeclaredQcow2;
        }
        DiskSupport::DeclaredQcow2Candidate
    }
}

/// Parsed machine identity and all disk attachments from one domain XML.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoxesDomainRecord {
    pub name: String,
    pub uuid: String,
    pub is_active: bool,
    pub provenance: BoxesProvenance,
    pub disks: Vec<DiskAttachment>,
}

impl BoxesDomainRecord {
    pub fn is_boxes_created(&self) -> bool {
        self.provenance.is_verified()
    }

    /// Return inactive, declared QCOW2 candidates only.
    ///
    /// Active-domain disks remain visible in `disks`, but are deliberately
    /// excluded from this candidate iterator. This is still only an inventory
    /// gate; the worker must independently verify locks and file identity.
    pub fn declared_qcow2_candidates(&self) -> impl Iterator<Item = &DiskAttachment> {
        self.disks.iter().filter(|disk| {
            self.is_boxes_created()
                && !self.is_active
                && disk.support() == DiskSupport::DeclaredQcow2Candidate
        })
    }
}

/// Parse a libvirt domain XML snapshot without making any system calls.
///
/// Namespace matching uses the namespace URI, never the arbitrary XML prefix.
/// Missing or malformed Boxes metadata is classified as unverified. Invalid
/// domain XML or missing core identity fields returns an error.
pub fn parse_domain_xml(xml: &str, is_active: bool) -> Result<BoxesDomainRecord, String> {
    let document = Document::parse(xml).map_err(|error| format!("invalid domain XML: {error}"))?;
    let root = document.root_element();
    if root.tag_name().name() != "domain" {
        return Err("unexpected XML root: expected <domain>".to_owned());
    }

    let name = child_text(root, "name")
        .filter(|value| !value.is_empty())
        .ok_or_else(|| "domain XML is missing <name>".to_owned())?;
    let uuid = child_text(root, "uuid")
        .filter(|value| !value.is_empty())
        .ok_or_else(|| "domain XML is missing <uuid>".to_owned())?;

    let provenance = parse_boxes_provenance(root);
    let disks = root
        .children()
        .find(|node| node.is_element() && node.tag_name().name() == "devices")
        .map(parse_disks)
        .unwrap_or_default();

    Ok(BoxesDomainRecord {
        name,
        uuid,
        is_active,
        provenance,
        disks,
    })
}

fn child_text(parent: Node<'_, '_>, name: &str) -> Option<String> {
    parent
        .children()
        .find(|node| node.is_element() && node.tag_name().name() == name)
        .and_then(|node| node.text())
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
}

fn parse_boxes_provenance(root: Node<'_, '_>) -> BoxesProvenance {
    let Some(metadata) = root
        .children()
        .find(|node| node.is_element() && node.tag_name().name() == "metadata")
    else {
        return BoxesProvenance::Unverified;
    };

    let has_marker = |namespace: &str| {
        metadata.descendants().any(|node| {
            node.is_element()
                && node.tag_name().name() == "gnome-boxes"
                && node.tag_name().namespace() == Some(namespace)
        })
    };

    if has_marker(BOXES_METADATA_NAMESPACE) {
        BoxesProvenance::CurrentNamespace
    } else if has_marker(BOXES_LEGACY_METADATA_NAMESPACE) {
        BoxesProvenance::LegacyNamespace
    } else {
        BoxesProvenance::Unverified
    }
}

fn parse_disks(devices: Node<'_, '_>) -> Vec<DiskAttachment> {
    devices
        .children()
        .filter(|node| node.is_element() && node.tag_name().name() == "disk")
        .map(parse_disk)
        .collect()
}

fn parse_disk(node: Node<'_, '_>) -> DiskAttachment {
    let source_node = node
        .children()
        .find(|child| child.is_element() && child.tag_name().name() == "source");
    let driver_node = node
        .children()
        .find(|child| child.is_element() && child.tag_name().name() == "driver");
    let target_node = node
        .children()
        .find(|child| child.is_element() && child.tag_name().name() == "target");

    let source_type = match node.attribute("type").unwrap_or_default() {
        "file" => DiskSourceType::File,
        "block" => DiskSourceType::Block,
        "network" => DiskSourceType::Network,
        "volume" => DiskSourceType::Volume,
        _ => DiskSourceType::Unknown,
    };

    let source = source_node
        .and_then(|source| match source_type {
            DiskSourceType::File => source.attribute("file"),
            DiskSourceType::Block => source.attribute("dev"),
            DiskSourceType::Network => source
                .attribute("name")
                .or_else(|| source.attribute("file")),
            DiskSourceType::Volume => source.attribute("volume"),
            DiskSourceType::Unknown => source
                .attribute("file")
                .or_else(|| source.attribute("dev"))
                .or_else(|| source.attribute("name")),
        })
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned);

    let device_type = match node.attribute("device").unwrap_or("disk") {
        "disk" => DiskDeviceType::Disk,
        "cdrom" => DiskDeviceType::Cdrom,
        "floppy" => DiskDeviceType::Floppy,
        _ => DiskDeviceType::Other,
    };

    DiskAttachment {
        source_type,
        source,
        device_type,
        target_device: target_node
            .and_then(|target| target.attribute("dev"))
            .map(str::to_owned),
        target_bus: target_node
            .and_then(|target| target.attribute("bus"))
            .map(str::to_owned),
        driver_format: driver_node
            .and_then(|driver| driver.attribute("type"))
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_owned),
        read_only: node
            .children()
            .any(|child| child.is_element() && child.tag_name().name() == "readonly"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DOMAIN_PREFIXED: &str = r#"
        <domain type="kvm">
          <name>boxes-test</name>
          <uuid>11111111-2222-3333-4444-555555555555</uuid>
          <metadata>
            <b:gnome-boxes xmlns:b="https://wiki.gnome.org/Apps/Boxes">
              <os-state>installed</os-state>
            </b:gnome-boxes>
          </metadata>
          <devices>
            <disk type="file" device="disk">
              <driver name="qemu" type="qcow2"/>
              <source file="/home/test/.local/share/gnome-boxes/images/disk.qcow2"/>
              <target dev="vda" bus="virtio"/>
            </disk>
            <disk type="file" device="cdrom">
              <driver name="qemu" type="raw"/>
              <source file="/tmp/installer.iso"/>
              <target dev="sda" bus="sata"/>
              <readonly/>
            </disk>
          </devices>
        </domain>
    "#;

    // Regression fixture based on a real GNOME Boxes domain XML snapshot.
    // The disk filename intentionally has no extension, and the empty CD-ROM
    // attachment must not be mistaken for an optimizable disk.
    #[test]
    fn recognizes_real_gnome_boxes_domain_with_extensionless_qcow2_disk() {
        let xml = r#"
            <domain type='kvm'>
              <name>alpinelinux3</name>
              <uuid>c9069cf9-16ac-4319-8c57-6b9f78d97a17</uuid>
              <metadata>
                <boxes:gnome-boxes xmlns:boxes="https://wiki.gnome.org/Apps/Boxes">
                  <os-state>installed</os-state>
                  <media-id>http://alpinelinux.org/alpinelinux/3.23:12</media-id>
                </boxes:gnome-boxes>
              </metadata>
              <devices>
                <disk type='file' device='disk'>
                  <driver name='qemu' type='qcow2' cache='writeback'/>
                  <source file='/home/test/.local/share/gnome-boxes/images/alpinelinux3'/>
                  <target dev='vda' bus='virtio'/>
                </disk>
                <disk type='file' device='cdrom'>
                  <driver name='qemu' type='raw'/>
                  <target dev='hdc' bus='sata'/>
                  <readonly/>
                </disk>
              </devices>
            </domain>
        "#;

        let domain = parse_domain_xml(xml, false).unwrap();
        assert_eq!(domain.name, "alpinelinux3");
        assert_eq!(domain.provenance, BoxesProvenance::CurrentNamespace);
        assert_eq!(domain.disks.len(), 2);

        let candidates: Vec<_> = domain.declared_qcow2_candidates().collect();
        assert_eq!(candidates.len(), 1);
        assert_eq!(
            candidates[0].source.as_deref(),
            Some("/home/test/.local/share/gnome-boxes/images/alpinelinux3")
        );
        assert_eq!(candidates[0].driver_format.as_deref(), Some("qcow2"));
        assert_eq!(domain.disks[1].support(), DiskSupport::NotADisk);
    }

    #[test]
    fn identifies_current_namespace_independent_of_prefix() {
        let domain = parse_domain_xml(DOMAIN_PREFIXED, false).unwrap();
        assert_eq!(domain.provenance, BoxesProvenance::CurrentNamespace);
        assert!(domain.is_boxes_created());
    }

    #[test]
    fn extracts_all_disk_attachments_and_targets() {
        let domain = parse_domain_xml(DOMAIN_PREFIXED, false).unwrap();
        assert_eq!(domain.disks.len(), 2);
        assert_eq!(domain.disks[0].target_device.as_deref(), Some("vda"));
        assert_eq!(domain.disks[0].target_bus.as_deref(), Some("virtio"));
        assert_eq!(domain.disks[1].device_type, DiskDeviceType::Cdrom);
        assert_eq!(domain.disks[1].support(), DiskSupport::NotADisk);
    }

    #[test]
    fn only_writable_file_backed_declared_qcow2_disks_are_candidates() {
        let domain = parse_domain_xml(DOMAIN_PREFIXED, false).unwrap();
        let candidates: Vec<_> = domain.declared_qcow2_candidates().collect();
        assert_eq!(candidates.len(), 1);
        assert_eq!(
            candidates[0].source.as_deref(),
            Some("/home/test/.local/share/gnome-boxes/images/disk.qcow2")
        );
    }

    #[test]
    fn recognizes_legacy_namespace() {
        let xml =
            DOMAIN_PREFIXED.replace(BOXES_METADATA_NAMESPACE, BOXES_LEGACY_METADATA_NAMESPACE);
        let domain = parse_domain_xml(&xml, false).unwrap();
        assert_eq!(domain.provenance, BoxesProvenance::LegacyNamespace);
    }

    #[test]
    fn missing_boxes_metadata_never_authorizes_a_candidate() {
        let xml = DOMAIN_PREFIXED.replace(
            r#"<metadata>
            <b:gnome-boxes xmlns:b="https://wiki.gnome.org/Apps/Boxes">
              <os-state>installed</os-state>
            </b:gnome-boxes>
          </metadata>"#,
            "",
        );
        let domain = parse_domain_xml(&xml, false).unwrap();
        assert_eq!(domain.provenance, BoxesProvenance::Unverified);
        assert_eq!(domain.declared_qcow2_candidates().count(), 0);
    }

    #[test]
    fn rejects_non_file_sources_and_missing_qcow2_driver_format() {
        let xml = DOMAIN_PREFIXED.replace(
            r#"<disk type="file" device="disk">
              <driver name="qemu" type="qcow2"/>
              <source file="/home/test/.local/share/gnome-boxes/images/disk.qcow2"/>
              <target dev="vda" bus="virtio"/>
            </disk>"#,
            r#"<disk type="network" device="disk">
              <driver name="qemu" type="qcow2"/>
              <source protocol="rbd" name="pool/image"/>
              <target dev="vda" bus="virtio"/>
            </disk>
            <disk type="file" device="disk">
              <source file="/tmp/unknown-format.img"/>
              <target dev="vdb" bus="virtio"/>
            </disk>"#,
        );
        let domain = parse_domain_xml(&xml, false).unwrap();
        assert_eq!(domain.disks[0].support(), DiskSupport::NotFileBacked);
        assert_eq!(
            domain.disks[1].support(),
            DiskSupport::FormatNotDeclaredQcow2
        );
        assert_eq!(domain.declared_qcow2_candidates().count(), 0);
    }

    #[test]
    fn active_domain_has_no_optimization_candidates() {
        let domain = parse_domain_xml(DOMAIN_PREFIXED, true).unwrap();
        assert!(domain.is_active);
        assert_eq!(domain.disks.len(), 2);
        assert_eq!(domain.declared_qcow2_candidates().count(), 0);
    }

    #[test]
    fn blank_file_source_is_treated_as_missing() {
        let xml = DOMAIN_PREFIXED.replace(
            "/home/test/.local/share/gnome-boxes/images/disk.qcow2",
            "   ",
        );
        let domain = parse_domain_xml(&xml, false).unwrap();
        assert_eq!(domain.disks[0].source, None);
        assert_eq!(domain.disks[0].support(), DiskSupport::MissingSource);
        assert_eq!(domain.declared_qcow2_candidates().count(), 0);
    }

    #[test]
    fn relative_file_source_is_not_a_declared_candidate() {
        let xml = DOMAIN_PREFIXED.replace(
            "/home/test/.local/share/gnome-boxes/images/disk.qcow2",
            "images/disk.qcow2",
        );
        let domain = parse_domain_xml(&xml, false).unwrap();
        assert_eq!(domain.disks[0].support(), DiskSupport::InvalidSourcePath);
        assert_eq!(domain.declared_qcow2_candidates().count(), 0);
    }

    #[test]
    fn trims_source_and_driver_format_without_changing_internal_path_spaces() {
        let xml = DOMAIN_PREFIXED
            .replace(
                "/home/test/.local/share/gnome-boxes/images/disk.qcow2",
                "  /home/test/Virtual Machines/disk image.qcow2  ",
            )
            .replace("type=\"qcow2\"", "type=\" qcow2  \"");
        let domain = parse_domain_xml(&xml, false).unwrap();
        assert_eq!(
            domain.disks[0].source.as_deref(),
            Some("/home/test/Virtual Machines/disk image.qcow2")
        );
        assert_eq!(domain.disks[0].driver_format.as_deref(), Some("qcow2"));
        assert_eq!(
            domain.disks[0].support(),
            DiskSupport::DeclaredQcow2Candidate
        );
    }

    #[test]
    fn whitespace_only_driver_format_is_not_accepted() {
        let xml = DOMAIN_PREFIXED.replace("type=\"qcow2\"", "type=\"   \"");
        let domain = parse_domain_xml(&xml, false).unwrap();
        assert_eq!(domain.disks[0].driver_format, None);
        assert_eq!(
            domain.disks[0].support(),
            DiskSupport::FormatNotDeclaredQcow2
        );
    }

    #[test]
    fn malformed_xml_fails_closed() {
        assert!(parse_domain_xml("<domain><metadata>", false).is_err());
    }

    #[test]
    fn non_domain_xml_is_rejected() {
        assert!(parse_domain_xml("<metadata/>", false).is_err());
    }
}
