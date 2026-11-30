//! Read-only libvirt adapter for GNOME Boxes session discovery.
//!
//! This adapter intentionally opens a read-only connection and only enumerates
//! domain state and XML. It never starts, stops, defines, modifies or deletes
//! domains and never reads or changes disk contents.

use virt::{connect::Connect, sys};

use super::boxes_discovery::{BoxesDomainRecord, parse_domain_xml};

/// GNOME Boxes' standard per-user QEMU/libvirt session URI.
pub const GNOME_BOXES_SESSION_URI: &str = "qemu+unix:///session";

/// One domain returned by a single configured libvirt connection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LibvirtDomainSnapshot {
    pub record: BoxesDomainRecord,
    /// None means libvirt could not determine persistence for this domain.
    pub is_persistent: Option<bool>,
}

/// A non-fatal problem while inspecting one domain. Other domains remain visible.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DomainDiscoveryIssue {
    pub domain_name: Option<String>,
    pub message: String,
}

/// Result of one read-only libvirt connection scan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LibvirtDiscoverySnapshot {
    pub connection_uri: String,
    pub domains: Vec<LibvirtDomainSnapshot>,
    pub issues: Vec<DomainDiscoveryIssue>,
}

/// Abstraction boundary for discovery providers, allowing tests and future
/// configured-source providers without coupling the UI to libvirt.
pub trait LibvirtDomainProvider {
    fn discover_domains(&self) -> Result<LibvirtDiscoverySnapshot, String>;
}

/// Read-only provider for one explicitly configured libvirt connection URI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadOnlyLibvirtProvider {
    uri: String,
}

impl ReadOnlyLibvirtProvider {
    pub fn new(uri: impl Into<String>) -> Result<Self, String> {
        let uri = uri.into();
        if uri.trim().is_empty() {
            return Err("libvirt connection URI must not be empty".to_owned());
        }

        Ok(Self { uri })
    }

    pub fn gnome_boxes_session() -> Self {
        Self {
            uri: GNOME_BOXES_SESSION_URI.to_owned(),
        }
    }

    pub fn uri(&self) -> &str {
        &self.uri
    }
}

impl LibvirtDomainProvider for ReadOnlyLibvirtProvider {
    fn discover_domains(&self) -> Result<LibvirtDiscoverySnapshot, String> {
        let connection = Connect::open_read_only(Some(&self.uri))
            .map_err(|error| format!("cannot open read-only libvirt connection: {error}"))?;

        let connection_uri = connection
            .uri()
            .unwrap_or_else(|_| self.uri.clone());

        let flags = sys::VIR_CONNECT_LIST_DOMAINS_ACTIVE
            | sys::VIR_CONNECT_LIST_DOMAINS_INACTIVE;
        let domains = connection
            .list_all_domains(flags)
            .map_err(|error| format!("cannot enumerate libvirt domains: {error}"))?;

        let mut snapshot = LibvirtDiscoverySnapshot {
            connection_uri,
            domains: Vec::with_capacity(domains.len()),
            issues: Vec::new(),
        };

        for domain in domains {
            let domain_name = domain.name().ok();

            let is_active = match domain.is_active() {
                Ok(value) => value,
                Err(error) => {
                    snapshot.issues.push(DomainDiscoveryIssue {
                        domain_name,
                        message: format!("cannot determine domain state: {error}"),
                    });
                    continue;
                }
            };

            let is_persistent = match domain.is_persistent() {
                Ok(value) => Some(value),
                Err(error) => {
                    snapshot.issues.push(DomainDiscoveryIssue {
                        domain_name: domain_name.clone(),
                        message: format!("cannot determine domain persistence: {error}"),
                    });
                    None
                }
            };

            let xml = match domain.xml_desc(0) {
                Ok(xml) => xml,
                Err(error) => {
                    snapshot.issues.push(DomainDiscoveryIssue {
                        domain_name,
                        message: format!("cannot read domain XML: {error}"),
                    });
                    continue;
                }
            };

            match parse_domain_xml(&xml, is_active) {
                Ok(record) => snapshot.domains.push(LibvirtDomainSnapshot {
                    record,
                    is_persistent,
                }),
                Err(error) => snapshot.issues.push(DomainDiscoveryIssue {
                    domain_name,
                    message: format!("cannot parse domain XML: {error}"),
                }),
            }
        }

        snapshot.domains.sort_by(|left, right| {
            left.record
                .name
                .to_lowercase()
                .cmp(&right.record.name.to_lowercase())
                .then_with(|| left.record.uuid.cmp(&right.record.uuid))
        });

        Ok(snapshot)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn boxes_provider_uses_the_explicit_session_uri() {
        let provider = ReadOnlyLibvirtProvider::gnome_boxes_session();
        assert_eq!(provider.uri(), GNOME_BOXES_SESSION_URI);
    }

    #[test]
    fn rejects_an_empty_connection_uri() {
        assert!(ReadOnlyLibvirtProvider::new("  ").is_err());
    }

    #[test]
    fn accepts_an_explicit_test_driver_uri() {
        let provider = ReadOnlyLibvirtProvider::new("test:///default").unwrap();
        assert_eq!(provider.uri(), "test:///default");
    }
}
