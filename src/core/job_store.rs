//! Durable worker-owned job records and append-only transition history.
use super::artifact_inspection::{ArtifactInspectionReport, ArtifactKind};
use super::jobs::JobState;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JobRecord {
    pub id: String,
    pub machine_id: String,
    pub disk_id: String,
    pub source_path: String,
    pub fingerprint: String,
    pub state: JobState,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
    pub error: Option<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JobTransition {
    pub sequence: i64,
    pub job_id: String,
    pub from_state: Option<JobState>,
    pub to_state: JobState,
    pub timestamp_ms: i64,
    pub detail: Option<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ArtifactInspectionReportRecord {
    pub id: String,
    pub job_id: String,
    pub inspected_at_ms: i64,
    pub report: serde_json::Value,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtifactRecord {
    pub id: String,
    pub job_id: String,
    pub kind: ArtifactKind,
    pub path: String,
    pub recorded_at_ms: i64,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkerHeartbeat {
    pub instance_id: String,
    pub process_id: u32,
    pub started_at_ms: i64,
    pub heartbeat_at_ms: i64,
}
pub struct JobStore {
    connection: Mutex<Connection>,
}

/// Reject database paths that could redirect permission changes or writes.
fn validate_database_file(path: &Path) -> Result<(), String> {
    match std::fs::symlink_metadata(path) {
        Ok(metadata) => {
            if metadata.file_type().is_symlink() || !metadata.is_file() {
                return Err("database path is not a regular non-symlink file".to_owned());
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::MetadataExt;
                if metadata.nlink() != 1 {
                    return Err("database file has multiple hard links".to_owned());
                }
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(format!("cannot inspect database file: {error}")),
    }
    Ok(())
}

fn open_database_connection(path: &Path) -> Result<Connection, String> {
    validate_database_file(path)?;
    #[cfg(unix)]
    {
        let flags = rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE
            | rusqlite::OpenFlags::SQLITE_OPEN_CREATE
            | rusqlite::OpenFlags::SQLITE_OPEN_NOFOLLOW;
        let connection = Connection::open_with_flags(path, flags)
            .map_err(|error| format!("cannot open database without following symlinks: {error}"))?;
        validate_database_file(path)?;
        Ok(connection)
    }
    #[cfg(not(unix))]
    {
        Connection::open(path).map_err(|error| format!("cannot open database: {error}"))
    }
}

impl JobStore {
    pub fn open_default() -> Result<Self, String> {
        let path = default_path()?;
        let parent = path.parent().ok_or("missing parent")?;
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700))
                .map_err(|e| e.to_string())?;
        }
        Self::open(&path)
    }
    pub fn open(path: &Path) -> Result<Self, String> {
        let parent = path.parent().ok_or("missing parent")?;
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        let c = open_database_connection(path)?;
        c.busy_timeout(std::time::Duration::from_secs(5))
            .map_err(|e| e.to_string())?;
        c.pragma_update(None, "foreign_keys", "ON")
            .map_err(|e| e.to_string())?;
        c.execute_batch("CREATE TABLE IF NOT EXISTS jobs(id TEXT PRIMARY KEY,machine_id TEXT NOT NULL,disk_id TEXT NOT NULL,source_path TEXT NOT NULL,fingerprint TEXT NOT NULL,state TEXT NOT NULL,created_at_ms INTEGER NOT NULL,updated_at_ms INTEGER NOT NULL,error TEXT); CREATE TABLE IF NOT EXISTS job_transitions(sequence INTEGER PRIMARY KEY AUTOINCREMENT,job_id TEXT NOT NULL REFERENCES jobs(id),from_state TEXT,to_state TEXT NOT NULL,timestamp_ms INTEGER NOT NULL,detail TEXT); CREATE INDEX IF NOT EXISTS idx_job_history ON job_transitions(job_id,sequence); CREATE INDEX IF NOT EXISTS idx_job_updated ON jobs(updated_at_ms DESC); CREATE TRIGGER IF NOT EXISTS job_transitions_no_update BEFORE UPDATE ON job_transitions BEGIN SELECT RAISE(ABORT, 'job transition history is immutable'); END; CREATE TRIGGER IF NOT EXISTS job_transitions_no_delete BEFORE DELETE ON job_transitions WHEN OLD.job_id NOT LIKE 'diagnostic-%' BEGIN SELECT RAISE(ABORT, 'job transition history is immutable'); END; CREATE TABLE IF NOT EXISTS worker_lease(singleton INTEGER PRIMARY KEY CHECK(singleton=1),instance_id TEXT NOT NULL,process_id INTEGER NOT NULL,started_at_ms INTEGER NOT NULL,heartbeat_at_ms INTEGER NOT NULL); CREATE TABLE IF NOT EXISTS job_artifacts(id TEXT PRIMARY KEY,job_id TEXT NOT NULL REFERENCES jobs(id),kind TEXT NOT NULL CHECK(kind IN ('backup','staging_image','rollback_image','temporary_directory')),path TEXT NOT NULL,recorded_at_ms INTEGER NOT NULL,UNIQUE(job_id,kind,path)); CREATE INDEX IF NOT EXISTS idx_job_artifacts_job ON job_artifacts(job_id,recorded_at_ms); CREATE TABLE IF NOT EXISTS artifact_inspection_reports(id TEXT PRIMARY KEY,job_id TEXT NOT NULL REFERENCES jobs(id),inspected_at_ms INTEGER NOT NULL,api_version INTEGER NOT NULL,report_json TEXT NOT NULL CHECK(length(report_json)<=1048576)); CREATE INDEX IF NOT EXISTS idx_artifact_reports_job ON artifact_inspection_reports(job_id,inspected_at_ms,id); CREATE TRIGGER IF NOT EXISTS artifact_inspection_reports_no_update BEFORE UPDATE ON artifact_inspection_reports BEGIN SELECT RAISE(ABORT, 'artifact inspection reports are immutable'); END; CREATE TRIGGER IF NOT EXISTS artifact_inspection_reports_no_delete BEFORE DELETE ON artifact_inspection_reports BEGIN SELECT RAISE(ABORT, 'artifact inspection reports are immutable'); END;").map_err(|e|e.to_string())?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            validate_database_file(path)?;
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
                .map_err(|e| e.to_string())?;
        }
        Ok(Self {
            connection: Mutex::new(c),
        })
    }
    /// Durable record only: no validation or authorization of the source path.
    pub fn create_queued(
        &self,
        id: &str,
        machine_id: &str,
        disk_id: &str,
        path: &str,
        fingerprint: &str,
    ) -> Result<JobRecord, String> {
        for (label, value, max) in [
            ("id", id, 128usize),
            ("machine", machine_id, 256),
            ("disk", disk_id, 256),
            ("path", path, 4096),
            ("fingerprint", fingerprint, 512),
        ] {
            if value.trim().is_empty() || value.len() > max {
                return Err(format!("invalid {label}"));
            }
        }
        let now = now_ms()?;
        let mut c = self.connection.lock().map_err(|_| "store mutex poisoned")?;
        let tx = c.transaction().map_err(|e| e.to_string())?;
        tx.execute(
            "INSERT INTO jobs VALUES(?1,?2,?3,?4,?5,?6,?7,?7,NULL)",
            params![
                id,
                machine_id,
                disk_id,
                path,
                fingerprint,
                JobState::Queued.as_str(),
                now
            ],
        )
        .map_err(|e| e.to_string())?;
        tx.execute("INSERT INTO job_transitions(job_id,from_state,to_state,timestamp_ms,detail) VALUES(?1,NULL,?2,?3,'Job accepted')",params![id,JobState::Queued.as_str(),now]).map_err(|e|e.to_string())?;
        tx.commit().map_err(|e| e.to_string())?;
        Ok(JobRecord {
            id: id.into(),
            machine_id: machine_id.into(),
            disk_id: disk_id.into(),
            source_path: path.into(),
            fingerprint: fingerprint.into(),
            state: JobState::Queued,
            created_at_ms: now,
            updated_at_ms: now,
            error: None,
        })
    }
    pub fn transition(
        &self,
        id: &str,
        next: JobState,
        detail: Option<&str>,
    ) -> Result<JobRecord, String> {
        if detail.is_some_and(|s| s.len() > 4096) {
            return Err("transition detail too large".into());
        }
        let now = now_ms()?;
        let mut c = self.connection.lock().map_err(|_| "store mutex poisoned")?;
        let tx = c.transaction().map_err(|e| e.to_string())?;
        let current_text: String = tx
            .query_row("SELECT state FROM jobs WHERE id=?1", [id], |r| r.get(0))
            .map_err(|e| e.to_string())?;
        let current = JobState::parse(&current_text)?;
        if !current.allows(next) {
            return Err(format!("invalid transition {current:?} -> {next:?}"));
        }
        let from = current.as_str();
        let to = next.as_str();
        tx.execute("UPDATE jobs SET state=?2,updated_at_ms=?3,error=CASE WHEN ?2=?5 THEN ?4 ELSE NULL END WHERE id=?1",params![id,to,now,detail,JobState::Failed.as_str()]).map_err(|e|e.to_string())?;
        tx.execute("INSERT INTO job_transitions(job_id,from_state,to_state,timestamp_ms,detail) VALUES(?1,?2,?3,?4,?5)",params![id,from,to,now,detail]).map_err(|e|e.to_string())?;
        let record = read_job(&tx, id)?;
        tx.commit().map_err(|e| e.to_string())?;
        Ok(record)
    }
    /// Conservatively mark work that was active when the worker stopped.
    ///
    /// Queued jobs are left untouched because no execution had begun. Active
    /// jobs become Interrupted and require explicit reconciliation before any
    /// future action. The state update and history entry are one transaction.
    pub fn interrupt_active_jobs_after_restart(&self) -> Result<usize, String> {
        let active_states = JobState::active_state_names();
        let now = now_ms()?;
        let mut c = self.connection.lock().map_err(|_| "store mutex poisoned")?;
        let tx = c.transaction().map_err(|e| e.to_string())?;
        let placeholders = std::iter::repeat_n("?", active_states.len())
            .collect::<Vec<_>>()
            .join(",");
        let sql = format!(
            "SELECT id,state FROM jobs WHERE state IN ({placeholders}) ORDER BY created_at_ms"
        );
        let active = {
            let mut statement = tx.prepare(&sql).map_err(|e| e.to_string())?;
            let rows = statement
                .query_map(rusqlite::params_from_iter(active_states.iter()), |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
                })
                .map_err(|e| e.to_string())?;
            rows.collect::<Result<Vec<_>, _>>()
                .map_err(|e| e.to_string())?
        };

        for (id, state_text) in &active {
            let previous = JobState::parse(state_text)?;
            tx.execute(
                "UPDATE jobs SET state=?4,updated_at_ms=?2,error=NULL WHERE id=?1 AND state=?3",
                params![id, now, state_text, JobState::Interrupted.as_str()],
            )
            .map_err(|e| e.to_string())?;
            tx.execute(
                "INSERT INTO job_transitions(job_id,from_state,to_state,timestamp_ms,detail) VALUES(?1,?2,?3,?4,'Worker restarted while this job was active; reconciliation is required before resuming')",
                params![id, previous.as_str(), JobState::Interrupted.as_str(), now],
            )
            .map_err(|e| e.to_string())?;
        }

        tx.commit().map_err(|e| e.to_string())?;
        Ok(active.len())
    }

    /// Return durable transitions that mark a job interrupted by worker restart.
    /// The immutable transition history lets startup retry audit delivery after a
    /// crash or an EventStore write failure.
    pub fn restart_interruption_transitions(&self) -> Result<Vec<JobTransition>, String> {
        const DETAIL: &str = "Worker restarted while this job was active; reconciliation is required before resuming";
        let connection = self.connection.lock().map_err(|_| "store mutex poisoned")?;
        let mut statement = connection
            .prepare(
                "SELECT sequence,job_id,from_state,to_state,timestamp_ms,detail
                 FROM job_transitions
                 WHERE to_state=?1 AND detail=?2
                 ORDER BY sequence",
            )
            .map_err(|error| error.to_string())?;
        let rows = statement
            .query_map(params![JobState::Interrupted.as_str(), DETAIL], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, Option<String>>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, i64>(4)?,
                    row.get::<_, Option<String>>(5)?,
                ))
            })
            .map_err(|error| error.to_string())?;
        let mut transitions = Vec::new();
        for row in rows {
            let (sequence, job_id, from_state, to_state, timestamp_ms, detail) =
                row.map_err(|error| error.to_string())?;
            transitions.push(JobTransition {
                sequence,
                job_id,
                from_state: from_state
                    .map(|state| JobState::parse(&state))
                    .transpose()?,
                to_state: JobState::parse(&to_state)?,
                timestamp_ms,
                detail,
            });
        }
        Ok(transitions)
    }

    /// Persist the current OS-locked worker instance and its first heartbeat.
    pub fn register_worker_heartbeat(
        &self,
        instance_id: &str,
        process_id: u32,
    ) -> Result<WorkerHeartbeat, String> {
        if instance_id.trim().is_empty() || instance_id.len() > 128 {
            return Err("invalid worker instance identifier".to_owned());
        }
        let now = now_ms()?;
        let connection = self.connection.lock().map_err(|_| "store mutex poisoned")?;
        connection.execute(
            "INSERT INTO worker_lease(singleton,instance_id,process_id,started_at_ms,heartbeat_at_ms) VALUES(1,?1,?2,?3,?3) ON CONFLICT(singleton) DO UPDATE SET instance_id=excluded.instance_id,process_id=excluded.process_id,started_at_ms=excluded.started_at_ms,heartbeat_at_ms=excluded.heartbeat_at_ms",
            params![instance_id, i64::from(process_id), now],
        ).map_err(|error| error.to_string())?;
        Ok(WorkerHeartbeat {
            instance_id: instance_id.to_owned(),
            process_id,
            started_at_ms: now,
            heartbeat_at_ms: now,
        })
    }

    /// Update heartbeat only while this exact worker instance still owns the row.
    pub fn update_worker_heartbeat(&self, instance_id: &str) -> Result<bool, String> {
        let now = now_ms()?;
        let connection = self.connection.lock().map_err(|_| "store mutex poisoned")?;
        let updated = connection
            .execute(
                "UPDATE worker_lease SET heartbeat_at_ms=?2 WHERE singleton=1 AND instance_id=?1",
                params![instance_id, now],
            )
            .map_err(|error| error.to_string())?;
        Ok(updated == 1)
    }

    pub fn worker_heartbeat(&self) -> Result<Option<WorkerHeartbeat>, String> {
        let connection = self.connection.lock().map_err(|_| "store mutex poisoned")?;
        connection.query_row(
            "SELECT instance_id,process_id,started_at_ms,heartbeat_at_ms FROM worker_lease WHERE singleton=1",
            [],
            |row| Ok(WorkerHeartbeat {
                instance_id: row.get(0)?,
                process_id: row.get::<_, i64>(1)? as u32,
                started_at_ms: row.get(2)?,
                heartbeat_at_ms: row.get(3)?,
            }),
        ).optional().map_err(|error| error.to_string())
    }

    pub fn clear_worker_heartbeat(&self, instance_id: &str) -> Result<bool, String> {
        let connection = self.connection.lock().map_err(|_| "store mutex poisoned")?;
        let deleted = connection
            .execute(
                "DELETE FROM worker_lease WHERE singleton=1 AND instance_id=?1",
                [instance_id],
            )
            .map_err(|error| error.to_string())?;
        Ok(deleted == 1)
    }

    /// Register an exact artifact path in the durable job manifest.
    /// No filesystem access is performed; inspection is a separate read-only step.
    pub fn register_artifact(
        &self,
        id: &str,
        job_id: &str,
        kind: ArtifactKind,
        path: &str,
    ) -> Result<ArtifactRecord, String> {
        if id.trim().is_empty() || id.len() > 128 {
            return Err("invalid artifact identifier".to_owned());
        }
        if path.trim().is_empty() || path.len() > 4096 || !Path::new(path).is_absolute() {
            return Err(
                "artifact path must be a non-empty absolute path of at most 4096 bytes".to_owned(),
            );
        }
        if path.as_bytes().contains(&0) {
            return Err("artifact path contains a NUL byte".to_owned());
        }
        let kind_name = artifact_kind_name(kind);
        let recorded_at_ms = now_ms()?;
        let connection = self.connection.lock().map_err(|_| "store mutex poisoned")?;
        connection.execute(
            "INSERT INTO job_artifacts(id,job_id,kind,path,recorded_at_ms) VALUES(?1,?2,?3,?4,?5)",
            params![id, job_id, kind_name, path, recorded_at_ms],
        ).map_err(|error| error.to_string())?;
        Ok(ArtifactRecord {
            id: id.to_owned(),
            job_id: job_id.to_owned(),
            kind,
            path: path.to_owned(),
            recorded_at_ms,
        })
    }

    /// Return manifest entries in deterministic order.
    pub fn list_artifacts(&self, job_id: &str) -> Result<Vec<ArtifactRecord>, String> {
        let connection = self.connection.lock().map_err(|_| "store mutex poisoned")?;
        let mut statement = connection.prepare(
            "SELECT id,job_id,kind,path,recorded_at_ms FROM job_artifacts WHERE job_id=?1 ORDER BY recorded_at_ms,id"
        ).map_err(|error| error.to_string())?;
        let rows = statement
            .query_map([job_id], |row| {
                let kind_text: String = row.get(2)?;
                let kind = parse_artifact_kind(&kind_text).map_err(|error| {
                    rusqlite::Error::FromSqlConversionFailure(
                        2,
                        rusqlite::types::Type::Text,
                        Box::new(std::io::Error::other(error)),
                    )
                })?;
                Ok(ArtifactRecord {
                    id: row.get(0)?,
                    job_id: row.get(1)?,
                    kind,
                    path: row.get(3)?,
                    recorded_at_ms: row.get(4)?,
                })
            })
            .map_err(|error| error.to_string())?;
        rows.map(|row| row.map_err(|error| error.to_string()))
            .collect()
    }

    /// Append a versioned metadata-only inspection report for an existing job.
    /// The JSON is retained verbatim and protected by immutable SQLite triggers.
    pub fn append_artifact_inspection_report(
        &self,
        id: &str,
        job_id: &str,
        report: &ArtifactInspectionReport,
    ) -> Result<ArtifactInspectionReportRecord, String> {
        if id.trim().is_empty() || id.len() > 160 {
            return Err("invalid artifact inspection report identifier".to_owned());
        }
        if report.job_id != job_id {
            return Err("artifact inspection report job ID mismatch".to_owned());
        }
        let report_json = serde_json::to_string(report)
            .map_err(|error| format!("cannot serialize artifact inspection report: {error}"))?;
        if report_json.len() > 1_048_576 {
            return Err("artifact inspection report exceeds 1 MiB".to_owned());
        }
        let inspected_at_ms = now_ms()?;
        let connection = self.connection.lock().map_err(|_| "store mutex poisoned")?;
        connection.execute(
            "INSERT INTO artifact_inspection_reports(id,job_id,inspected_at_ms,api_version,report_json) VALUES(?1,?2,?3,?4,?5)",
            params![id, job_id, inspected_at_ms, report.api_version, report_json],
        ).map_err(|error| error.to_string())?;
        Ok(ArtifactInspectionReportRecord {
            id: id.to_owned(),
            job_id: job_id.to_owned(),
            inspected_at_ms,
            report: serde_json::to_value(report)
                .map_err(|error| format!("cannot convert artifact inspection report: {error}"))?,
        })
    }

    /// Return append-only inspection history, newest report first.
    pub fn list_artifact_inspection_reports(
        &self,
        job_id: &str,
        limit: usize,
    ) -> Result<Vec<ArtifactInspectionReportRecord>, String> {
        let connection = self.connection.lock().map_err(|_| "store mutex poisoned")?;
        let mut statement = connection.prepare(
            "SELECT id,job_id,inspected_at_ms,report_json FROM artifact_inspection_reports WHERE job_id=?1 ORDER BY inspected_at_ms DESC,rowid DESC LIMIT ?2"
        ).map_err(|error| error.to_string())?;
        let rows = statement
            .query_map(params![job_id, limit.clamp(1, 100) as i64], |row| {
                let report_json: String = row.get(3)?;
                let report = serde_json::from_str(&report_json).map_err(|error| {
                    rusqlite::Error::FromSqlConversionFailure(
                        3,
                        rusqlite::types::Type::Text,
                        Box::new(error),
                    )
                })?;
                Ok(ArtifactInspectionReportRecord {
                    id: row.get(0)?,
                    job_id: row.get(1)?,
                    inspected_at_ms: row.get(2)?,
                    report,
                })
            })
            .map_err(|error| error.to_string())?;
        rows.map(|row| row.map_err(|error| error.to_string()))
            .collect()
    }

    pub fn get(&self, id: &str) -> Result<JobRecord, String> {
        let c = self.connection.lock().map_err(|_| "store mutex poisoned")?;
        read_job(&c, id)
    }
    pub fn list(&self, limit: usize) -> Result<Vec<JobRecord>, String> {
        let c = self.connection.lock().map_err(|_| "store mutex poisoned")?;
        let mut s=c.prepare("SELECT id,machine_id,disk_id,source_path,fingerprint,state,created_at_ms,updated_at_ms,error FROM jobs ORDER BY updated_at_ms DESC LIMIT ?1").map_err(|e|e.to_string())?;
        let rows = s
            .query_map([limit.clamp(1, 200) as i64], row_job)
            .map_err(|e| e.to_string())?;
        rows.map(|r| r.map_err(|e| e.to_string())).collect()
    }
    /// Remove only explicitly namespaced diagnostic fixtures; never touches disk images.
    pub fn delete_diagnostic_fixture(&self, id: &str) -> Result<(), String> {
        if !id.starts_with("diagnostic-") {
            return Err("refusing to delete a non-diagnostic job".into());
        }
        let mut c = self.connection.lock().map_err(|_| "store mutex poisoned")?;
        let tx = c.transaction().map_err(|e| e.to_string())?;
        tx.execute("DELETE FROM job_transitions WHERE job_id=?1", [id])
            .map_err(|e| e.to_string())?;
        let deleted = tx
            .execute("DELETE FROM jobs WHERE id=?1", [id])
            .map_err(|e| e.to_string())?;
        if deleted == 0 {
            return Err("diagnostic job not found".into());
        }
        tx.commit().map_err(|e| e.to_string())
    }
    pub fn transitions(&self, id: &str) -> Result<Vec<JobTransition>, String> {
        let c = self.connection.lock().map_err(|_| "store mutex poisoned")?;
        let mut s=c.prepare("SELECT sequence,job_id,from_state,to_state,timestamp_ms,detail FROM job_transitions WHERE job_id=?1 ORDER BY sequence").map_err(|e|e.to_string())?;
        let rows = s
            .query_map([id], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, Option<String>>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, i64>(4)?,
                    r.get::<_, Option<String>>(5)?,
                ))
            })
            .map_err(|e| e.to_string())?;
        let mut out = Vec::new();
        for row in rows {
            let (a, b, c, d, e, f) = row.map_err(|e| e.to_string())?;
            out.push(JobTransition {
                sequence: a,
                job_id: b,
                from_state: c.map(|s| JobState::parse(&s)).transpose()?,
                to_state: JobState::parse(&d)?,
                timestamp_ms: e,
                detail: f,
            });
        }
        Ok(out)
    }
}
fn read_job(c: &Connection, id: &str) -> Result<JobRecord, String> {
    c.query_row("SELECT id,machine_id,disk_id,source_path,fingerprint,state,created_at_ms,updated_at_ms,error FROM jobs WHERE id=?1",[id],row_job).map_err(|e|e.to_string())
}
fn row_job(r: &rusqlite::Row<'_>) -> rusqlite::Result<JobRecord> {
    let s: String = r.get(5)?;
    let state = JobState::parse(&s).map_err(|e| {
        rusqlite::Error::FromSqlConversionFailure(
            5,
            rusqlite::types::Type::Text,
            Box::new(std::io::Error::other(e)),
        )
    })?;
    Ok(JobRecord {
        id: r.get(0)?,
        machine_id: r.get(1)?,
        disk_id: r.get(2)?,
        source_path: r.get(3)?,
        fingerprint: r.get(4)?,
        state,
        created_at_ms: r.get(6)?,
        updated_at_ms: r.get(7)?,
        error: r.get(8)?,
    })
}

fn artifact_kind_name(kind: ArtifactKind) -> &'static str {
    match kind {
        ArtifactKind::Backup => "backup",
        ArtifactKind::StagingImage => "staging_image",
        ArtifactKind::RollbackImage => "rollback_image",
        ArtifactKind::TemporaryDirectory => "temporary_directory",
    }
}
fn parse_artifact_kind(value: &str) -> Result<ArtifactKind, String> {
    match value {
        "backup" => Ok(ArtifactKind::Backup),
        "staging_image" => Ok(ArtifactKind::StagingImage),
        "rollback_image" => Ok(ArtifactKind::RollbackImage),
        "temporary_directory" => Ok(ArtifactKind::TemporaryDirectory),
        _ => Err(format!("unknown artifact kind: {value}")),
    }
}
fn now_ms() -> Result<i64, String> {
    i64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|e| e.to_string())?
            .as_millis(),
    )
    .map_err(|e| e.to_string())
}
fn default_path() -> Result<PathBuf, String> {
    if let Some(x) = std::env::var_os("XDG_STATE_HOME") {
        Ok(PathBuf::from(x).join("boxes-image-optimizer/events.sqlite3"))
    } else {
        let h = std::env::var_os("HOME").ok_or("HOME unavailable")?;
        Ok(PathBuf::from(h).join(".local/state/boxes-image-optimizer/events.sqlite3"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};
    fn p() -> PathBuf {
        std::env::temp_dir().join(format!(
            "boxes-job-{}-{}.db",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ))
    }
    fn cleanup(p: &Path) {
        let _ = std::fs::remove_file(p);
        let _ = std::fs::remove_file(p.with_extension("db-wal"));
        let _ = std::fs::remove_file(p.with_extension("db-shm"));
    }

    #[test]
    fn artifact_inspection_reports_are_durable_versioned_and_job_scoped() {
        let path = p();
        let report = ArtifactInspectionReport {
            api_version: 1,
            job_id: "job-report".to_owned(),
            entries: Vec::new(),
        };
        {
            let store = JobStore::open(&path).unwrap();
            store
                .create_queued("job-report", "m", "d", "/disk", "fp")
                .unwrap();
            store
                .create_queued("other-job", "m", "d", "/other", "fp")
                .unwrap();
            let saved = store
                .append_artifact_inspection_report("report-1", "job-report", &report)
                .unwrap();
            assert_eq!(saved.report["api_version"], 1);
            assert_eq!(
                store
                    .list_artifact_inspection_reports("job-report", 10)
                    .unwrap()
                    .len(),
                1
            );
            assert!(
                store
                    .list_artifact_inspection_reports("other-job", 10)
                    .unwrap()
                    .is_empty()
            );
        }
        {
            let store = JobStore::open(&path).unwrap();
            let reports = store
                .list_artifact_inspection_reports("job-report", 10)
                .unwrap();
            assert_eq!(reports.len(), 1);
            assert_eq!(reports[0].id, "report-1");
            assert_eq!(reports[0].report["job_id"], "job-report");
        }
        cleanup(&path);
    }

    #[test]
    fn artifact_inspection_report_history_rejects_update_and_delete() {
        let path = p();
        let store = JobStore::open(&path).unwrap();
        store
            .create_queued("job-immutable", "m", "d", "/disk", "fp")
            .unwrap();
        let report = ArtifactInspectionReport {
            api_version: 1,
            job_id: "job-immutable".to_owned(),
            entries: Vec::new(),
        };
        store
            .append_artifact_inspection_report("immutable-report", "job-immutable", &report)
            .unwrap();
        let connection = store.connection.lock().unwrap();
        assert!(connection.execute(
            "UPDATE artifact_inspection_reports SET report_json='{}' WHERE id='immutable-report'", []
        ).is_err());
        assert!(
            connection
                .execute(
                    "DELETE FROM artifact_inspection_reports WHERE id='immutable-report'",
                    []
                )
                .is_err()
        );
        drop(connection);
        assert_eq!(
            store
                .list_artifact_inspection_reports("job-immutable", 10)
                .unwrap()
                .len(),
            1
        );
        drop(store);
        cleanup(&path);
    }

    #[test]
    fn artifact_inspection_report_rejects_mismatched_job_and_unknown_job() {
        let path = p();
        let store = JobStore::open(&path).unwrap();
        store
            .create_queued("job-real", "m", "d", "/disk", "fp")
            .unwrap();
        let report = ArtifactInspectionReport {
            api_version: 1,
            job_id: "job-other".to_owned(),
            entries: Vec::new(),
        };
        assert!(
            store
                .append_artifact_inspection_report("mismatch", "job-real", &report)
                .is_err()
        );
        let matching = ArtifactInspectionReport {
            api_version: 1,
            job_id: "missing-job".to_owned(),
            entries: Vec::new(),
        };
        assert!(
            store
                .append_artifact_inspection_report("missing", "missing-job", &matching)
                .is_err()
        );
        drop(store);
        cleanup(&path);
    }

    #[test]
    fn artifact_manifest_is_durable_and_scoped_to_its_job() {
        let path = p();
        let artifact_path = "/tmp/boxes-worker-test/backup.qcow2";
        {
            let store = JobStore::open(&path).unwrap();
            store
                .create_queued("job-artifacts", "m", "d", "/source.qcow2", "fp")
                .unwrap();
            let record = store
                .register_artifact(
                    "artifact-backup-1",
                    "job-artifacts",
                    ArtifactKind::Backup,
                    artifact_path,
                )
                .unwrap();
            assert_eq!(record.kind, ArtifactKind::Backup);
            assert_eq!(record.path, artifact_path);
            assert_eq!(store.list_artifacts("job-artifacts").unwrap(), vec![record]);
            assert!(store.list_artifacts("other-job").unwrap().is_empty());
        }
        {
            let store = JobStore::open(&path).unwrap();
            let records = store.list_artifacts("job-artifacts").unwrap();
            assert_eq!(records.len(), 1);
            assert_eq!(records[0].id, "artifact-backup-1");
            assert_eq!(records[0].kind, ArtifactKind::Backup);
            assert_eq!(records[0].path, artifact_path);
        }
        cleanup(&path);
    }

    #[test]
    fn artifact_manifest_rejects_relative_paths_and_unknown_jobs() {
        let path = p();
        let store = JobStore::open(&path).unwrap();
        store
            .create_queued("job-artifacts", "m", "d", "/source.qcow2", "fp")
            .unwrap();
        assert!(
            store
                .register_artifact(
                    "relative",
                    "job-artifacts",
                    ArtifactKind::Backup,
                    "backup.qcow2"
                )
                .is_err()
        );
        assert!(
            store
                .register_artifact(
                    "unknown-job",
                    "missing-job",
                    ArtifactKind::Backup,
                    "/backup.qcow2"
                )
                .is_err()
        );
        drop(store);
        cleanup(&path);
    }

    #[test]
    fn reopen_preserves_record_and_history() {
        let p = p();
        {
            let s = JobStore::open(&p).unwrap();
            s.create_queued("job1", "machine", "disk", "/disk", "fp")
                .unwrap();
            s.transition("job1", JobState::Validating, None).unwrap();
            s.transition("job1", JobState::Preparing, None).unwrap();
        }
        {
            let s = JobStore::open(&p).unwrap();
            assert_eq!(s.get("job1").unwrap().state, JobState::Preparing);
            assert_eq!(s.transitions("job1").unwrap().len(), 3);
            assert_eq!(s.list(10).unwrap().len(), 1);
        }
        cleanup(&p);
    }
    #[test]
    fn rejects_invalid_transition_without_mutating_record() {
        let p = p();
        let s = JobStore::open(&p).unwrap();
        s.create_queued("j", "m", "d", "/d", "fp").unwrap();
        assert!(s.transition("j", JobState::Completed, None).is_err());
        assert_eq!(s.get("j").unwrap().state, JobState::Queued);
        assert_eq!(s.transitions("j").unwrap().len(), 1);
        drop(s);
        cleanup(&p);
    }
    #[test]
    fn restart_marks_active_jobs_interrupted_but_preserves_queued_jobs() {
        let p = p();
        let s = JobStore::open(&p).unwrap();
        s.create_queued("queued", "m", "d", "/queued", "fp")
            .unwrap();
        s.create_queued("active", "m", "d", "/active", "fp")
            .unwrap();
        s.transition("active", JobState::Validating, None).unwrap();
        s.transition("active", JobState::Preparing, None).unwrap();

        assert_eq!(s.interrupt_active_jobs_after_restart().unwrap(), 1);
        assert_eq!(s.get("queued").unwrap().state, JobState::Queued);
        assert_eq!(s.get("active").unwrap().state, JobState::Interrupted);

        let history = s.transitions("active").unwrap();
        assert_eq!(history.len(), 4);
        assert_eq!(
            history.last().unwrap().from_state,
            Some(JobState::Preparing)
        );
        assert_eq!(history.last().unwrap().to_state, JobState::Interrupted);
        assert!(
            history
                .last()
                .unwrap()
                .detail
                .as_deref()
                .unwrap()
                .contains("reconciliation")
        );

        assert_eq!(s.interrupt_active_jobs_after_restart().unwrap(), 0);
        drop(s);
        cleanup(&p);
    }

    #[test]
    fn restart_interruption_transitions_remain_queryable_after_reopen() {
        let path = p();
        {
            let store = JobStore::open(&path).unwrap();
            store
                .create_queued("restart-audit-job", "m", "d", "/d", "fp")
                .unwrap();
            store
                .transition("restart-audit-job", JobState::Validating, None)
                .unwrap();
            assert_eq!(store.interrupt_active_jobs_after_restart().unwrap(), 1);
        }
        {
            let store = JobStore::open(&path).unwrap();
            let transitions = store.restart_interruption_transitions().unwrap();
            assert_eq!(transitions.len(), 1);
            assert_eq!(transitions[0].job_id, "restart-audit-job");
            assert_eq!(transitions[0].to_state, JobState::Interrupted);
            assert_eq!(transitions[0].from_state, Some(JobState::Validating));
            assert!(
                transitions[0]
                    .detail
                    .as_deref()
                    .unwrap()
                    .contains("Worker restarted")
            );
        }
        cleanup(&path);
    }

    #[test]
    fn restart_reconciliation_is_durable_and_idempotent_after_reopen() {
        let path = p();
        {
            let store = JobStore::open(&path).unwrap();
            store
                .create_queued("queued-after-restart", "m", "d", "/queued", "fp")
                .unwrap();
            store
                .create_queued("active-before-restart", "m", "d", "/active", "fp")
                .unwrap();
            store
                .transition("active-before-restart", JobState::Validating, None)
                .unwrap();
            store
                .transition("active-before-restart", JobState::Preparing, None)
                .unwrap();

            assert_eq!(store.interrupt_active_jobs_after_restart().unwrap(), 1);
            assert_eq!(
                store.get("active-before-restart").unwrap().state,
                JobState::Interrupted
            );
            assert_eq!(
                store.get("queued-after-restart").unwrap().state,
                JobState::Queued
            );
        }

        {
            let store = JobStore::open(&path).unwrap();
            let interrupted = store.get("active-before-restart").unwrap();
            let queued = store.get("queued-after-restart").unwrap();
            let interrupted_history = store.transitions("active-before-restart").unwrap();
            let queued_history = store.transitions("queued-after-restart").unwrap();

            assert_eq!(interrupted.state, JobState::Interrupted);
            assert_eq!(queued.state, JobState::Queued);
            assert_eq!(interrupted_history.len(), 4);
            assert_eq!(queued_history.len(), 1);
            assert_eq!(
                interrupted_history.last().unwrap().from_state,
                Some(JobState::Preparing)
            );
            assert_eq!(
                interrupted_history.last().unwrap().to_state,
                JobState::Interrupted
            );
            assert_eq!(
                interrupted_history
                    .iter()
                    .filter(|transition| transition.to_state == JobState::Interrupted)
                    .count(),
                1
            );

            // A second startup reconciliation must not append another transition.
            assert_eq!(store.interrupt_active_jobs_after_restart().unwrap(), 0);
            assert_eq!(store.transitions("active-before-restart").unwrap().len(), 4);
            assert_eq!(
                store.get("active-before-restart").unwrap().state,
                JobState::Interrupted
            );

            // The persisted restart state must feed the same reconciliation policy:
            // queued work is excluded, while interrupted work remains blocked.
            let plan = super::super::recovery_coordinator::RecoveryCoordinator::build(
                &store.list(10).unwrap(),
                None,
                &std::collections::HashMap::new(),
                &std::collections::HashMap::new(),
            );
            assert_eq!(plan.entries.len(), 1);
            assert_eq!(plan.entries[0].job_id, "active-before-restart");
            assert_eq!(plan.entries[0].state, JobState::Interrupted);
            assert_eq!(
                plan.entries[0].disposition,
                super::super::recovery_coordinator::RecoveryDisposition::InventoryUnavailable
            );
            assert_ne!(
                plan.entries[0].disposition,
                super::super::recovery_coordinator::RecoveryDisposition::EvidenceConsistentAwaitingCoordinator
            );
        }

        cleanup(&path);
    }

    #[test]
    fn transition_history_rejects_direct_update_and_non_diagnostic_delete() {
        let p = p();
        let s = JobStore::open(&p).unwrap();
        s.create_queued("normal-job", "m", "d", "/d", "fp").unwrap();

        let connection = s.connection.lock().unwrap();
        let update = connection.execute(
            "UPDATE job_transitions SET detail='tampered' WHERE job_id='normal-job'",
            [],
        );
        assert!(update.is_err());
        let delete =
            connection.execute("DELETE FROM job_transitions WHERE job_id='normal-job'", []);
        assert!(delete.is_err());
        drop(connection);

        assert_eq!(s.transitions("normal-job").unwrap().len(), 1);
        drop(s);
        cleanup(&p);
    }

    #[test]
    fn diagnostic_fixture_history_can_only_be_deleted_through_scoped_cleanup() {
        let p = p();
        let s = JobStore::open(&p).unwrap();
        s.create_queued("diagnostic-fixture", "m", "d", "/d", "fp")
            .unwrap();
        assert!(s.delete_diagnostic_fixture("diagnostic-fixture").is_ok());
        assert!(s.get("diagnostic-fixture").is_err());
        drop(s);
        cleanup(&p);
    }

    #[test]
    fn worker_heartbeat_is_durable_and_instance_scoped() {
        let path = p();
        let store = JobStore::open(&path).unwrap();
        let registered = store.register_worker_heartbeat("worker-a", 1234).unwrap();
        assert_eq!(registered.process_id, 1234);
        assert_eq!(
            store.worker_heartbeat().unwrap().unwrap().instance_id,
            "worker-a"
        );
        assert!(!store.update_worker_heartbeat("other-worker").unwrap());
        assert!(!store.clear_worker_heartbeat("other-worker").unwrap());
        assert!(store.update_worker_heartbeat("worker-a").unwrap());
        assert!(store.clear_worker_heartbeat("worker-a").unwrap());
        assert!(store.worker_heartbeat().unwrap().is_none());
        drop(store);
        cleanup(&path);
    }

    #[cfg(unix)]
    #[test]
    fn database_open_rejects_symlinks_and_hardlinks_before_permission_changes() {
        use std::os::unix::fs::{PermissionsExt, symlink};

        let target = p();
        let link = target.with_extension("link");
        let hardlink = target.with_extension("hardlink");
        std::fs::write(&target, b"preserve-me").unwrap();
        std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o644)).unwrap();

        symlink(&target, &link).unwrap();
        assert!(open_database_connection(&link).is_err());
        std::fs::remove_file(&link).unwrap();

        std::fs::hard_link(&target, &hardlink).unwrap();
        assert!(open_database_connection(&hardlink).is_err());
        assert_eq!(
            std::fs::metadata(&target).unwrap().permissions().mode() & 0o777,
            0o644
        );
        assert_eq!(std::fs::read(&target).unwrap(), b"preserve-me");

        std::fs::remove_file(&hardlink).unwrap();
        std::fs::remove_file(&target).unwrap();
    }

    #[test]
    fn rejects_duplicate_id() {
        let p = p();
        let s = JobStore::open(&p).unwrap();
        s.create_queued("j", "m", "d", "/d", "fp").unwrap();
        assert!(s.create_queued("j", "m", "d", "/d", "fp").is_err());
        drop(s);
        cleanup(&p);
    }
}
