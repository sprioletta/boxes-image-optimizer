//! D-Bus entry point for the independent per-user worker process.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

static SHUTDOWN_REQUESTED: AtomicBool = AtomicBool::new(false);

extern "C" fn request_shutdown(_: libc::c_int) {
    SHUTDOWN_REQUESTED.store(true, Ordering::Relaxed);
}

fn install_signal_handlers() -> std::io::Result<()> {
    let mut action: libc::sigaction = unsafe { std::mem::zeroed() };
    action.sa_sigaction = request_shutdown as *const () as libc::sighandler_t;
    action.sa_flags = 0;
    unsafe {
        libc::sigemptyset(&mut action.sa_mask);
        if libc::sigaction(libc::SIGINT, &action, std::ptr::null_mut()) != 0 {
            return Err(std::io::Error::last_os_error());
        }
        if libc::sigaction(libc::SIGTERM, &action, std::ptr::null_mut()) != 0 {
            return Err(std::io::Error::last_os_error());
        }
    }
    Ok(())
}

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

    /// Inspect the exact artifacts registered in one job manifest and persist
    /// the metadata-only report. This does not alter artifacts or authorize recovery.
    fn inspect_job_artifacts(&self, id: &str) -> zbus::fdo::Result<String> {
        self.runtime
            .inspect_job_artifacts_json(id)
            .map_err(zbus::fdo::Error::Failed)
    }

    /// Return immutable artifact inspection report history for one job.
    fn list_artifact_inspection_reports(
        &self,
        id: &str,
        limit: u16,
    ) -> zbus::fdo::Result<String> {
        self.runtime
            .artifact_inspection_reports_json(id, usize::from(limit))
            .map_err(zbus::fdo::Error::Failed)
    }

    /// Return a read-only assessment of interrupted jobs; this never resumes work.
    fn get_recovery_plan(&self) -> zbus::fdo::Result<String> {
        self.runtime
            .recovery_plan_json()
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

    install_signal_handlers()?;
    eprintln!("Boxes Image Optimizer worker is available on the session D-Bus ({INTERFACE_NAME}).");
    while !SHUTDOWN_REQUESTED.load(Ordering::Relaxed) {
        std::thread::park_timeout(Duration::from_millis(250));
    }

    eprintln!("Boxes Image Optimizer worker is shutting down cleanly.");
    drop(_connection);
    Ok(())
}
