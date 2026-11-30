//! Non-blocking GTK-side client for the independent worker session D-Bus API.

use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::Duration;

use serde::Deserialize;
use zbus::blocking::{Connection, Proxy};

const BUS_NAME: &str = "io.github.sprioletta.BoxesImageOptimizer.Worker";
const OBJECT_PATH: &str = "/io/github/sprioletta/BoxesImageOptimizer/Worker";
const INTERFACE_NAME: &str = "io.github.sprioletta.BoxesImageOptimizer.Worker1";

#[derive(Debug)]
pub(super) enum ClientCommand {
    Refresh,
}

#[derive(Debug)]
pub(super) enum ClientEvent {
    Snapshot(WorkerSnapshot),
    Unavailable(String),
}

#[derive(Debug, Deserialize)]
pub(super) struct WorkerSnapshot {
    pub api_version: u32,
    pub status: String,
    pub last_refresh_unix_seconds: Option<u64>,
    pub inventory: Option<MachineInventory>,
    pub last_error: Option<String>,
}

#[derive(Debug, Deserialize)]
pub(super) struct MachineInventory {
    pub connection_uri: String,
    pub machines: Vec<Machine>,
    pub issues: Vec<DiscoveryIssue>,
}

#[derive(Debug, Deserialize)]
pub(super) struct Machine {
    pub id: String,
    pub name: String,
    pub active: bool,
    pub persistent: Option<bool>,
    pub trust: String,
    pub disks: Vec<MachineDisk>,
}

#[derive(Debug, Deserialize)]
pub(super) struct MachineDisk {
    pub id: String,
    pub attachment: DiskAttachment,
    pub declared_candidate: bool,
}

#[derive(Debug, Deserialize)]
pub(super) struct DiskAttachment {
    pub source_type: String,
    pub source: Option<String>,
    pub device_type: String,
    pub target_device: Option<String>,
    pub target_bus: Option<String>,
    pub driver_format: Option<String>,
    pub read_only: bool,
}

#[derive(Debug, Deserialize)]
pub(super) struct DiscoveryIssue {
    pub domain_name: Option<String>,
    pub message: String,
}

/// Start a dedicated D-Bus client thread. All blocking D-Bus calls stay off
/// the GTK main thread; the UI receives typed snapshots through a channel.
pub(super) fn spawn_client() -> (Receiver<ClientEvent>, Sender<ClientCommand>) {
    let (event_sender, event_receiver) = mpsc::channel();
    let (command_sender, command_receiver) = mpsc::channel();

    thread::Builder::new()
        .name("boxes-worker-dbus-client".to_owned())
        .spawn(move || client_loop(event_sender, command_receiver))
        .expect("failed to start worker D-Bus client thread");

    (event_receiver, command_sender)
}

fn client_loop(events: Sender<ClientEvent>, commands: Receiver<ClientCommand>) {
    loop {
        let connection = match Connection::session() {
            Ok(connection) => connection,
            Err(error) => {
                let _ = events.send(ClientEvent::Unavailable(format!(
                    "Cannot connect to the user session D-Bus: {error}"
                )));
                if wait_or_refresh(&commands, Duration::from_secs(3)) {
                    continue;
                }
                return;
            }
        };

        let proxy = match Proxy::new(&connection, BUS_NAME, OBJECT_PATH, INTERFACE_NAME) {
            Ok(proxy) => proxy,
            Err(error) => {
                let _ = events.send(ClientEvent::Unavailable(format!(
                    "Worker service is not available: {error}"
                )));
                if wait_or_refresh(&commands, Duration::from_secs(3)) {
                    continue;
                }
                return;
            }
        };

        let mut reconnect = false;
        loop {
            match read_snapshot(&proxy) {
                Ok(snapshot) => {
                    if events.send(ClientEvent::Snapshot(snapshot)).is_err() {
                        return;
                    }
                }
                Err(error) => {
                    let _ = events.send(ClientEvent::Unavailable(error));
                    reconnect = true;
                    break;
                }
            }

            match commands.recv_timeout(Duration::from_secs(5)) {
                Ok(ClientCommand::Refresh) => {
                    if let Err(error) = proxy.call::<_, _, ()>("Refresh", &()) {
                        let _ = events.send(ClientEvent::Unavailable(format!(
                            "Could not request an inventory refresh: {error}"
                        )));
                        reconnect = true;
                        break;
                    }
                    thread::sleep(Duration::from_secs(1));
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => return,
            }
        }

        if reconnect && wait_or_refresh(&commands, Duration::from_secs(2)) {
            continue;
        }
        if !reconnect {
            return;
        }
    }
}

fn read_snapshot(proxy: &Proxy<'_>) -> Result<WorkerSnapshot, String> {
    let json: String = proxy
        .call("GetSnapshot", &())
        .map_err(|error| format!("Worker snapshot request failed: {error}"))?;

    serde_json::from_str(&json)
        .map_err(|error| format!("Worker returned an incompatible snapshot: {error}"))
}

/// Wait before retrying. A refresh command also wakes the retry loop.
fn wait_or_refresh(commands: &Receiver<ClientCommand>, duration: Duration) -> bool {
    match commands.recv_timeout(duration) {
        Ok(ClientCommand::Refresh) | Err(mpsc::RecvTimeoutError::Timeout) => true,
        Err(mpsc::RecvTimeoutError::Disconnected) => false,
    }
}
