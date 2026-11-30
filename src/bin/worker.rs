//! D-Bus entry point for the independent per-user worker process.

use std::sync::Arc;

use boxes_image_optimizer::core::worker_runtime::WorkerRuntime;

const BUS_NAME: &str = "io.github.sprioletta.BoxesImageOptimizer.Worker";
const OBJECT_PATH: &str = "/io/github/sprioletta/BoxesImageOptimizer/Worker";
const INTERFACE_NAME: &str = "io.github.sprioletta.BoxesImageOptimizer.Worker1";

struct WorkerApi {
    runtime: Arc<WorkerRuntime>,
}

#[zbus::interface(name = "io.github.sprioletta.BoxesImageOptimizer.Worker1")]
impl WorkerApi {
    /// Return the latest cached worker and machine inventory state as JSON.
    fn get_snapshot(&self) -> String {
        self.runtime.snapshot_json().unwrap_or_else(|error| {
            format!(
                r#"{{"status":"error","error":{}}}"#,
                serde_json::to_string(&error)
                    .unwrap_or_else(|_| "\"serialization error\"".to_owned())
            )
        })
    }

    /// Return recent persisted audit events as a bounded JSON array.
    fn list_events(&self, limit: u16) -> zbus::fdo::Result<String> {
        self.runtime
            .recent_events_json(usize::from(limit))
            .map_err(zbus::fdo::Error::Failed)
    }

    /// Return a bounded list of persisted jobs as JSON.
    fn list_jobs(&self, limit: u16) -> zbus::fdo::Result<String> {
        self.runtime
            .list_jobs_json(usize::from(limit))
            .map_err(zbus::fdo::Error::Failed)
    }

    /// Return one persisted job by its opaque identifier.
    fn get_job(&self, id: &str) -> zbus::fdo::Result<String> {
        self.runtime
            .get_job_json(id)
            .map_err(zbus::fdo::Error::Failed)
    }

    /// Return the persisted transition history for one job.
    fn list_job_transitions(&self, id: &str) -> zbus::fdo::Result<String> {
        self.runtime
            .job_transitions_json(id)
            .map_err(zbus::fdo::Error::Failed)
    }

    /// Return the durable worker instance and most recent heartbeat as JSON.
    fn get_worker_heartbeat(&self) -> zbus::fdo::Result<String> {
        self.runtime
            .worker_heartbeat_json()
            .map_err(zbus::fdo::Error::Failed)
    }

    /// Queue a refresh. The method returns immediately; GetSnapshot reports
    /// the result when the background refresh completes.
    fn refresh(&self) -> zbus::fdo::Result<()> {
        self.runtime
            .request_refresh()
            .map_err(zbus::fdo::Error::Failed)
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let runtime = WorkerRuntime::start()?;
    let api = WorkerApi { runtime };

    let _connection = zbus::blocking::connection::Builder::session()?
        .name(BUS_NAME)?
        .serve_at(OBJECT_PATH, api)?
        .build()?;

    eprintln!("Boxes Image Optimizer worker is available on the session D-Bus ({INTERFACE_NAME}).");
    loop {
        std::thread::park();
    }
}
