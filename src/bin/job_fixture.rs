//! Safe diagnostic fixture utility for exercising the persistent job store.
//! It creates metadata-only records and never opens, reads, or modifies disk images.

use boxes_image_optimizer::core::{job_store::JobStore, jobs::JobState};
use std::time::{SystemTime, UNIX_EPOCH};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().collect();
    let store = JobStore::open_default()?;

    match args.get(1).map(String::as_str) {
        Some("create") if args.len() == 2 => {
            let stamp = SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis();
            let id = format!("diagnostic-{}-{stamp}", std::process::id());
            store.create_queued(
                &id,
                "diagnostic-machine",
                "diagnostic-disk",
                "diagnostic://no-image-access",
                "diagnostic-only",
            )?;
            store.transition(
                &id,
                JobState::Validating,
                Some("Diagnostic fixture only; no image access"),
            )?;
            store.transition(
                &id,
                JobState::Preparing,
                Some("Persistence test checkpoint"),
            )?;
            println!("{id}");
        }
        Some("cleanup") if args.len() == 3 => {
            store.delete_diagnostic_fixture(&args[2])?;
            println!("Removed diagnostic fixture {}", args[2]);
        }
        _ => {
            eprintln!(
                "Usage: boxes-image-optimizer-job-fixture create | cleanup <diagnostic-job-id>"
            );
            std::process::exit(2);
        }
    }
    Ok(())
}
