//! Domain logic independent from the GTK user interface.

pub mod artifact_inspection;
pub mod boxes_discovery;
pub mod discovery;
pub mod event_store;
pub mod job_store;
pub mod jobs;
pub mod libvirt_provider;
pub mod machine_inventory;
pub mod worker_lease;
pub mod worker_runtime;

pub mod compression;
pub mod optimizer;
pub mod recovery;
pub mod recovery_coordinator;
pub mod secure_sqlite;
