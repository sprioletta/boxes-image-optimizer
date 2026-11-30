//! Application-level machine inventory assembled from read-only libvirt snapshots.
//!
//! This layer deliberately exposes domain data without GTK types and does not
//! inspect or modify disk files. Declared QCOW2 candidates are hints only;
//! mutation authorization remains the worker's responsibility.

use serde::Serialize;

use super::boxes_discovery::{BoxesProvenance, DiskAttachment, DiskSupport};
use super::libvirt_provider::{LibvirtDomainProvider, LibvirtDiscoverySnapshot};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum MachineTrust {
    BoxesCreated,
    Unverified,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MachineDisk {
    /// Stable within the machine snapshot; target device is preferred.
    pub id: String,
    pub attachment: DiskAttachment,
    /// True only for an inactive, Boxes-created, writable file-backed QCOW2
    /// attachment. This is not authorization to optimize the file.
    pub declared_candidate: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Machine {
    pub id: String,
    pub name: String,
    pub active: bool,
    pub persistent: Option<bool>,
    pub trust: MachineTrust,
    pub disks: Vec<MachineDisk>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MachineInventory {
    pub connection_uri: String,
    pub machines: Vec<Machine>,
    pub issues: Vec<super::libvirt_provider::DomainDiscoveryIssue>,
}

pub struct MachineInventoryService<P> {
    provider: P,
}

impl<P: LibvirtDomainProvider> MachineInventoryService<P> {
    pub fn new(provider: P) -> Self {
        Self { provider }
    }

    /// Refresh the inventory from one read-only provider snapshot.
    pub fn refresh(&self) -> Result<MachineInventory, String> {
        let snapshot = self.provider.discover_domains()?;
        Ok(map_snapshot(snapshot))
    }
}

fn map_snapshot(snapshot: LibvirtDiscoverySnapshot) -> MachineInventory {
    let machines = snapshot
        .domains
        .into_iter()
        .map(|domain| {
            let record = domain.record;
            let trust = match record.provenance {
                BoxesProvenance::CurrentNamespace | BoxesProvenance::LegacyNamespace => {
                    MachineTrust::BoxesCreated
                }
                BoxesProvenance::Unverified => MachineTrust::Unverified,
            };
            let mut disks: Vec<MachineDisk> = record
                .disks
                .into_iter()
                .enumerate()
                .map(|(index, attachment)| {
                    let declared_candidate = trust == MachineTrust::BoxesCreated
                        && !record.is_active
                        && attachment.support() == DiskSupport::DeclaredQcow2Candidate;
                    let id = attachment
                        .target_device
                        .clone()
                        .unwrap_or_else(|| format!("attachment-{index}"));
                    MachineDisk {
                        id,
                        attachment,
                        declared_candidate,
                    }
                })
                .collect();
            disks.sort_by(|left, right| left.id.cmp(&right.id));

            Machine {
                id: record.uuid,
                name: record.name,
                active: record.is_active,
                persistent: domain.is_persistent,
                trust,
                disks,
            }
        })
        .collect();

    MachineInventory {
        connection_uri: snapshot.connection_uri,
        machines,
        issues: snapshot.issues,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::boxes_discovery::{
        BoxesDomainRecord, BoxesProvenance, DiskDeviceType, DiskSourceType,
    };
    use crate::core::libvirt_provider::{
        DomainDiscoveryIssue, LibvirtDomainSnapshot,
    };

    struct FakeProvider(Result<LibvirtDiscoverySnapshot, String>);

    impl LibvirtDomainProvider for FakeProvider {
        fn discover_domains(&self) -> Result<LibvirtDiscoverySnapshot, String> {
            self.0.clone()
        }
    }

    fn sample_snapshot(provenance: BoxesProvenance, active: bool) -> LibvirtDiscoverySnapshot {
        LibvirtDiscoverySnapshot {
            connection_uri: "qemu+unix:///session".to_owned(),
            domains: vec![LibvirtDomainSnapshot {
                record: BoxesDomainRecord {
                    name: "alpinelinux3".to_owned(),
                    uuid: "c9069cf9-16ac-4319-8c57-6b9f78d97a17".to_owned(),
                    is_active: active,
                    provenance,
                    disks: vec![
                        DiskAttachment {
                            source_type: DiskSourceType::File,
                            source: Some("/home/test/.local/share/gnome-boxes/images/alpinelinux3".to_owned()),
                            device_type: DiskDeviceType::Disk,
                            target_device: Some("vda".to_owned()),
                            target_bus: Some("virtio".to_owned()),
                            driver_format: Some("qcow2".to_owned()),
                            read_only: false,
                        },
                    ],
                },
                is_persistent: Some(true),
            }],
            issues: vec![DomainDiscoveryIssue {
                domain_name: Some("other-domain".to_owned()),
                message: "test issue".to_owned(),
            }],
        }
    }

    #[test]
    fn maps_verified_inactive_boxes_machine_and_candidate_disk() {
        let service = MachineInventoryService::new(FakeProvider(Ok(sample_snapshot(
            BoxesProvenance::CurrentNamespace,
            false,
        ))));
        let inventory = service.refresh().unwrap();

        assert_eq!(inventory.connection_uri, "qemu+unix:///session");
        assert_eq!(inventory.machines.len(), 1);
        let machine = &inventory.machines[0];
        assert_eq!(machine.name, "alpinelinux3");
        assert_eq!(machine.trust, MachineTrust::BoxesCreated);
        assert_eq!(machine.disks.len(), 1);
        assert_eq!(machine.disks[0].id, "vda");
        assert!(machine.disks[0].declared_candidate);
        assert_eq!(inventory.issues.len(), 1);
    }

    #[test]
    fn unverified_or_active_machine_never_has_declared_candidates() {
        for (provenance, active) in [
            (BoxesProvenance::Unverified, false),
            (BoxesProvenance::CurrentNamespace, true),
        ] {
            let service = MachineInventoryService::new(FakeProvider(Ok(sample_snapshot(
                provenance, active,
            ))));
            let inventory = service.refresh().unwrap();
            assert!(!inventory.machines[0].disks[0].declared_candidate);
        }
    }

    #[test]
    fn provider_failure_is_propagated_without_fabricating_inventory() {
        let service = MachineInventoryService::new(FakeProvider(Err(
            "libvirt unavailable".to_owned(),
        )));
        assert_eq!(service.refresh().unwrap_err(), "libvirt unavailable");
    }
}
