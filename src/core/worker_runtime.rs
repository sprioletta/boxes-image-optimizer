//! Long-lived, UI-independent worker runtime.
//!
//! The worker owns discovery refreshes. D-Bus methods only read a cached
//! snapshot or enqueue a refresh request; they never perform libvirt I/O on
//! the D-Bus dispatch path.

use std::sync::{Arc, RwLock, mpsc};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::Serialize;

use super::machine_inventory::{MachineInventory, MachineInventoryService};
use super::libvirt_provider::ReadOnlyLibvirtProvider;

pub const WORKER_API_VERSION: u32 = 1;
pub const INVENTORY_REFRESH_INTERVAL: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, Serialize)]
pub struct WorkerSnapshot {
    pub api_version: u32,
    pub status: &'static str,
    pub last_refresh_unix_seconds: Option<u64>,
    pub inventory: Option<MachineInventory>,
    pub last_error: Option<String>,
}

impl Default for WorkerSnapshot {
    fn default() -> Self {
        Self {
            api_version: WORKER_API_VERSION,
            status: "starting",
            last_refresh_unix_seconds: None,
            inventory: None,
            last_error: None,
        }
    }
}

/// Shared read-only view of the worker's latest discovery state.
pub struct WorkerRuntime {
    snapshot: Arc<RwLock<WorkerSnapshot>>,
    refresh_sender: mpsc::SyncSender<()>,
}

impl WorkerRuntime {
    /// Start the background discovery loop using the native GNOME Boxes
    /// per-user libvirt session. The first refresh is requested immediately.
    pub fn start() -> Result<Arc<Self>, String> {
        let snapshot = Arc::new(RwLock::new(WorkerSnapshot::default()));
        let (refresh_sender, refresh_receiver) = mpsc::sync_channel(1);
        let worker_snapshot = Arc::clone(&snapshot);

        thread::Builder::new()
            .name("boxes-inventory-refresh".to_owned())
            .spawn(move || {
                let service =
                    MachineInventoryService::new(ReadOnlyLibvirtProvider::gnome_boxes_session());

                loop {
                    refresh_inventory(&service, &worker_snapshot);

                    match refresh_receiver.recv_timeout(INVENTORY_REFRESH_INTERVAL) {
                        Ok(()) | Err(mpsc::RecvTimeoutError::Timeout) => continue,
                        Err(mpsc::RecvTimeoutError::Disconnected) => break,
                    }
                }
            })
            .map_err(|error| format!("cannot start worker inventory thread: {error}"))?;

        Ok(Arc::new(Self {
            snapshot,
            refresh_sender,
        }))
    }

    /// Return the latest cached snapshot as JSON. This does not perform I/O.
    pub fn snapshot_json(&self) -> Result<String, String> {
        let snapshot = self
            .snapshot
            .read()
            .map_err(|_| "worker snapshot lock is poisoned".to_owned())?;
        serde_json::to_string(&*snapshot)
            .map_err(|error| format!("cannot serialize worker snapshot: {error}"))
    }

    /// Queue an asynchronous inventory refresh.
    pub fn request_refresh(&self) -> Result<(), String> {
        match self.refresh_sender.try_send(()) {
            Ok(()) | Err(mpsc::TrySendError::Full(())) => Ok(()),
            Err(mpsc::TrySendError::Disconnected(())) => {
                Err("worker inventory thread is unavailable".to_owned())
            }
        }
    }
}

fn refresh_inventory(
    service: &MachineInventoryService<ReadOnlyLibvirtProvider>,
    snapshot: &RwLock<WorkerSnapshot>,
) {
    let result = service.refresh();
    let refreshed_at = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .map(|duration| duration.as_secs());

    if let Ok(mut current) = snapshot.write() {
        current.last_refresh_unix_seconds = refreshed_at;
        match result {
            Ok(inventory) => {
                current.status = "ready";
                current.inventory = Some(inventory);
                current.last_error = None;
            }
            Err(error) => {
                current.status = "degraded";
                current.last_error = Some(error);
                // Preserve the last known good inventory on transient failures.
            }
        }
    }
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn initial_snapshot_exposes_versioned_starting_state() {
        let snapshot = WorkerSnapshot::default();
        let json = serde_json::to_value(snapshot).unwrap();

        assert_eq!(json["api_version"], WORKER_API_VERSION);
        assert_eq!(json["status"], "starting");
        assert!(json["inventory"].is_null());
        assert!(json["last_error"].is_null());
    }
}
