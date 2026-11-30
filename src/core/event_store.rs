//! Worker-owned SQLite storage for durable, structured audit events.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::Value;

const MAX_EVENT_MESSAGE_BYTES: usize = 4 * 1024;
const MAX_EVENT_CONTEXT_BYTES: usize = 16 * 1024;
const MAX_RETAINED_EVENTS: i64 = 10_000;
const MAX_QUERY_LIMIT: usize = 500;
const REDACTION_VERSION: u32 = 1;

#[derive(Debug, Clone)]
pub struct NewAuditEvent {
    pub severity: String,
    pub component: String,
    pub code: String,
    pub message: String,
    pub job_id: Option<String>,
    pub machine_id: Option<String>,
    pub disk_id: Option<String>,
    pub stage: Option<String>,
    pub duration_ms: Option<u64>,
    pub context: Value,
}

impl NewAuditEvent {
    pub fn new(
        severity: impl Into<String>,
        component: impl Into<String>,
        code: impl Into<String>,
        message: impl Into<String>,
    ) -> Self {
        Self {
            severity: severity.into(),
            component: component.into(),
            code: code.into(),
            message: message.into(),
            job_id: None,
            machine_id: None,
            disk_id: None,
            stage: None,
            duration_ms: None,
            context: Value::Null,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuditEvent {
    pub sequence: i64,
    pub timestamp_unix_millis: i64,
    pub severity: String,
    pub component: String,
    pub code: String,
    pub message: String,
    pub job_id: Option<String>,
    pub machine_id: Option<String>,
    pub disk_id: Option<String>,
    pub stage: Option<String>,
    pub duration_ms: Option<u64>,
    pub context: Value,
    pub redaction_version: u32,
}

/// SQLite-backed event history. The connection is serialized behind a mutex;
/// callers never share a raw SQLite connection with the GUI or D-Bus layer.
pub struct EventStore {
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

impl EventStore {
    pub fn open_default() -> Result<Self, String> {
        let path = default_database_path()?;
        let parent = path
            .parent()
            .ok_or_else(|| "event database path has no parent directory".to_owned())?;
        fs::create_dir_all(parent)
            .map_err(|error| format!("cannot create event database directory: {error}"))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(parent, fs::Permissions::from_mode(0o700))
                .map_err(|error| format!("cannot secure event database directory: {error}"))?;
        }
        Self::open(&path)
    }

    pub fn open(path: &Path) -> Result<Self, String> {
        let parent = path
            .parent()
            .ok_or_else(|| "event database path has no parent directory".to_owned())?;
        fs::create_dir_all(parent)
            .map_err(|error| format!("cannot create event database directory: {error}"))?;

        let connection = open_database_connection(path)?;
        connection
            .busy_timeout(std::time::Duration::from_secs(5))
            .map_err(|error| format!("cannot configure event database timeout: {error}"))?;
        connection
            .pragma_update(None, "journal_mode", "WAL")
            .map_err(|error| format!("cannot enable SQLite WAL mode: {error}"))?;
        connection
            .pragma_update(None, "synchronous", "FULL")
            .map_err(|error| format!("cannot configure SQLite durability: {error}"))?;
        connection
            .pragma_update(None, "foreign_keys", "ON")
            .map_err(|error| format!("cannot enable SQLite foreign keys: {error}"))?;

        connection
            .execute_batch(
                "
                CREATE TABLE IF NOT EXISTS schema_migrations (
                    version INTEGER PRIMARY KEY,
                    applied_at_unix_millis INTEGER NOT NULL
                );

                CREATE TABLE IF NOT EXISTS audit_events (
                    sequence INTEGER PRIMARY KEY AUTOINCREMENT,
                    timestamp_unix_millis INTEGER NOT NULL,
                    severity TEXT NOT NULL,
                    component TEXT NOT NULL,
                    code TEXT NOT NULL,
                    message TEXT NOT NULL,
                    job_id TEXT,
                    machine_id TEXT,
                    disk_id TEXT,
                    stage TEXT,
                    duration_ms INTEGER,
                    context_json TEXT NOT NULL,
                    redaction_version INTEGER NOT NULL
                );

                CREATE INDEX IF NOT EXISTS idx_audit_events_timestamp
                    ON audit_events(timestamp_unix_millis DESC);
                CREATE INDEX IF NOT EXISTS idx_audit_events_severity
                    ON audit_events(severity, timestamp_unix_millis DESC);
                CREATE INDEX IF NOT EXISTS idx_audit_events_job
                    ON audit_events(job_id, sequence DESC);

                INSERT OR IGNORE INTO schema_migrations(version, applied_at_unix_millis)
                VALUES (1, CAST(strftime('%s','now') AS INTEGER) * 1000);
                ",
            )
            .map_err(|error| format!("cannot initialize event database schema: {error}"))?;

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            validate_database_file(path)?;
            fs::set_permissions(path, fs::Permissions::from_mode(0o600))
                .map_err(|error| format!("cannot secure event database file: {error}"))?;
        }

        Ok(Self {
            connection: Mutex::new(connection),
        })
    }

    pub fn append(&self, event: NewAuditEvent) -> Result<i64, String> {
        validate_event(&event)?;
        let redacted_context = redact_context(&event.context);
        let context_json = serde_json::to_string(&redacted_context)
            .map_err(|error| format!("cannot serialize event context: {error}"))?;
        if context_json.len() > MAX_EVENT_CONTEXT_BYTES {
            return Err("event context exceeds the 16 KiB safety limit".to_owned());
        }

        let timestamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|error| format!("system clock is before Unix epoch: {error}"))?
            .as_millis();
        let timestamp = i64::try_from(timestamp)
            .map_err(|_| "event timestamp is outside the supported range".to_owned())?;
        let duration_ms = event
            .duration_ms
            .map(i64::try_from)
            .transpose()
            .map_err(|_| "event duration is outside the supported range".to_owned())?;

        let mut connection = self
            .connection
            .lock()
            .map_err(|_| "event database lock is poisoned".to_owned())?;
        let transaction = connection
            .transaction()
            .map_err(|error| format!("cannot start event transaction: {error}"))?;
        transaction
            .execute(
                "INSERT INTO audit_events (
                    timestamp_unix_millis, severity, component, code, message,
                    job_id, machine_id, disk_id, stage, duration_ms,
                    context_json, redaction_version
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
                params![
                    timestamp,
                    event.severity,
                    event.component,
                    event.code,
                    event.message,
                    event.job_id,
                    event.machine_id,
                    event.disk_id,
                    event.stage,
                    duration_ms,
                    context_json,
                    REDACTION_VERSION
                ],
            )
            .map_err(|error| format!("cannot persist audit event: {error}"))?;
        let sequence = transaction.last_insert_rowid();
        transaction
            .execute(
                "DELETE FROM audit_events
                 WHERE sequence NOT IN (
                    SELECT sequence FROM audit_events
                    ORDER BY sequence DESC LIMIT ?1
                 )",
                [MAX_RETAINED_EVENTS],
            )
            .map_err(|error| format!("cannot enforce event retention limit: {error}"))?;
        transaction
            .commit()
            .map_err(|error| format!("cannot commit audit event: {error}"))?;
        Ok(sequence)
    }

    /// Atomically append a job-scoped event only when its redacted context differs
    /// from the latest event with the same code. The mutex and SQLite transaction
    /// cover both comparison and insertion, preventing concurrent duplicate entries.
    pub fn append_if_context_changed_for_job_code(
        &self,
        event: NewAuditEvent,
    ) -> Result<bool, String> {
        validate_event(&event)?;
        let job_id = event
            .job_id
            .as_deref()
            .ok_or_else(|| "idempotent job event requires a job ID".to_owned())?;
        let redacted_context = redact_context(&event.context);
        let context_json = serde_json::to_string(&redacted_context)
            .map_err(|error| format!("cannot serialize event context: {error}"))?;
        if context_json.len() > MAX_EVENT_CONTEXT_BYTES {
            return Err("event context exceeds the 16 KiB safety limit".to_owned());
        }
        let timestamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|error| format!("system clock is before Unix epoch: {error}"))?
            .as_millis();
        let timestamp = i64::try_from(timestamp)
            .map_err(|_| "event timestamp is outside the supported range".to_owned())?;
        let duration_ms = event
            .duration_ms
            .map(i64::try_from)
            .transpose()
            .map_err(|_| "event duration is outside the supported range".to_owned())?;

        let mut connection = self
            .connection
            .lock()
            .map_err(|_| "event database lock is poisoned".to_owned())?;
        let transaction = connection
            .transaction()
            .map_err(|error| format!("cannot start event transaction: {error}"))?;
        let previous: Option<String> = transaction
            .query_row(
                "SELECT context_json FROM audit_events
                 WHERE job_id = ?1 AND code = ?2
                 ORDER BY sequence DESC LIMIT 1",
                params![job_id, event.code],
                |row| row.get(0),
            )
            .optional()
            .map_err(|error| format!("cannot query latest job audit context: {error}"))?;
        if previous.as_deref() == Some(context_json.as_str()) {
            transaction
                .commit()
                .map_err(|error| format!("cannot finish idempotent audit check: {error}"))?;
            return Ok(false);
        }

        transaction
            .execute(
                "INSERT INTO audit_events (
                    timestamp_unix_millis, severity, component, code, message,
                    job_id, machine_id, disk_id, stage, duration_ms,
                    context_json, redaction_version
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
                params![
                    timestamp,
                    event.severity,
                    event.component,
                    event.code,
                    event.message,
                    event.job_id,
                    event.machine_id,
                    event.disk_id,
                    event.stage,
                    duration_ms,
                    context_json,
                    REDACTION_VERSION
                ],
            )
            .map_err(|error| format!("cannot persist audit event: {error}"))?;
        transaction
            .execute(
                "DELETE FROM audit_events
                 WHERE sequence NOT IN (
                    SELECT sequence FROM audit_events
                    ORDER BY sequence DESC LIMIT ?1
                 )",
                [MAX_RETAINED_EVENTS],
            )
            .map_err(|error| format!("cannot enforce event retention limit: {error}"))?;
        transaction
            .commit()
            .map_err(|error| format!("cannot commit audit event: {error}"))?;
        Ok(true)
    }

    /// Return the most recent context for one job-scoped event code.
    /// This supports idempotent audit observations without scanning bounded history.
    pub fn latest_context_for_job_code(
        &self,
        job_id: &str,
        code: &str,
    ) -> Result<Option<Value>, String> {
        let connection = self
            .connection
            .lock()
            .map_err(|_| "event database lock is poisoned".to_owned())?;
        let context_json: Option<String> = connection
            .query_row(
                "SELECT context_json FROM audit_events
                 WHERE job_id = ?1 AND code = ?2
                 ORDER BY sequence DESC LIMIT 1",
                params![job_id, code],
                |row| row.get(0),
            )
            .optional()
            .map_err(|error| format!("cannot query latest job audit context: {error}"))?;
        context_json
            .map(|json| {
                serde_json::from_str(&json)
                    .map_err(|error| format!("stored audit context is invalid JSON: {error}"))
            })
            .transpose()
    }

    pub fn list_recent(&self, limit: usize) -> Result<Vec<AuditEvent>, String> {
        let limit = limit.clamp(1, MAX_QUERY_LIMIT) as i64;
        let connection = self
            .connection
            .lock()
            .map_err(|_| "event database lock is poisoned".to_owned())?;
        let mut statement = connection
            .prepare(
                "SELECT sequence, timestamp_unix_millis, severity, component, code,
                        message, job_id, machine_id, disk_id, stage, duration_ms,
                        context_json, redaction_version
                 FROM audit_events ORDER BY sequence DESC LIMIT ?1",
            )
            .map_err(|error| format!("cannot prepare event history query: {error}"))?;
        let rows = statement
            .query_map([limit], |row| {
                let context_json: String = row.get(11)?;
                let redaction_version: u32 = row.get(12)?;
                let duration_ms: Option<i64> = row.get(10)?;
                Ok((
                    AuditEvent {
                        sequence: row.get(0)?,
                        timestamp_unix_millis: row.get(1)?,
                        severity: row.get(2)?,
                        component: row.get(3)?,
                        code: row.get(4)?,
                        message: row.get(5)?,
                        job_id: row.get(6)?,
                        machine_id: row.get(7)?,
                        disk_id: row.get(8)?,
                        stage: row.get(9)?,
                        duration_ms: duration_ms.and_then(|value| u64::try_from(value).ok()),
                        context: Value::Null,
                        redaction_version,
                    },
                    context_json,
                ))
            })
            .map_err(|error| format!("cannot query event history: {error}"))?;

        let mut events = Vec::new();
        for row in rows {
            let (mut event, context_json) =
                row.map_err(|error| format!("cannot read event history row: {error}"))?;
            event.context = serde_json::from_str(&context_json)
                .map_err(|error| format!("stored event context is invalid JSON: {error}"))?;
            events.push(event);
        }
        Ok(events)
    }

    pub fn recent_json(&self, limit: usize) -> Result<String, String> {
        let events = self.list_recent(limit)?;
        serde_json::to_string(&events)
            .map_err(|error| format!("cannot serialize event history: {error}"))
    }
}

fn redact_context(value: &Value) -> Value {
    match value {
        Value::Object(object) => {
            let mut redacted = serde_json::Map::new();
            for (key, value) in object {
                let normalized = key.to_ascii_lowercase();
                let sensitive = [
                    "password",
                    "passwd",
                    "token",
                    "secret",
                    "authorization",
                    "cookie",
                    "private_key",
                    "privatekey",
                ]
                .iter()
                .any(|marker| normalized.contains(marker));
                redacted.insert(
                    key.clone(),
                    if sensitive {
                        Value::String("[REDACTED]".to_owned())
                    } else {
                        redact_context(value)
                    },
                );
            }
            Value::Object(redacted)
        }
        Value::Array(values) => Value::Array(values.iter().map(redact_context).collect()),
        _ => value.clone(),
    }
}

fn validate_event(event: &NewAuditEvent) -> Result<(), String> {
    if !matches!(
        event.severity.as_str(),
        "TRACE" | "DEBUG" | "INFO" | "WARN" | "ERROR"
    ) {
        return Err("event severity must be TRACE, DEBUG, INFO, WARN, or ERROR".to_owned());
    }
    for (field, value, max_bytes) in [
        ("component", event.component.as_str(), 128),
        ("code", event.code.as_str(), 128),
        ("message", event.message.as_str(), MAX_EVENT_MESSAGE_BYTES),
    ] {
        if value.trim().is_empty() {
            return Err(format!("event {field} cannot be empty"));
        }
        if value.len() > max_bytes {
            return Err(format!("event {field} exceeds its size limit"));
        }
    }
    Ok(())
}

fn default_database_path() -> Result<PathBuf, String> {
    if let Some(state_home) = std::env::var_os("XDG_STATE_HOME") {
        return Ok(PathBuf::from(state_home)
            .join("boxes-image-optimizer")
            .join("events.sqlite3"));
    }
    let home = std::env::var_os("HOME")
        .ok_or_else(|| "neither XDG_STATE_HOME nor HOME is available".to_owned())?;
    Ok(PathBuf::from(home)
        .join(".local")
        .join("state")
        .join("boxes-image-optimizer")
        .join("events.sqlite3"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temporary_database_path() -> PathBuf {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!(
            "boxes-image-optimizer-events-{}-{nonce}.sqlite3",
            std::process::id()
        ))
    }

    fn sample_event(message: &str) -> NewAuditEvent {
        let mut event = NewAuditEvent::new("INFO", "worker", "worker.test", message);
        event.context = serde_json::json!({"source": "unit-test"});
        event
    }

    #[test]
    fn persists_events_across_store_reopen() {
        let path = temporary_database_path();
        {
            let store = EventStore::open(&path).unwrap();
            store.append(sample_event("worker started")).unwrap();
        }
        {
            let store = EventStore::open(&path).unwrap();
            let events = store.list_recent(10).unwrap();
            assert_eq!(events.len(), 1);
            assert_eq!(events[0].message, "worker started");
            assert_eq!(events[0].context["source"], "unit-test");
        }
        let _ = fs::remove_file(&path);
        let _ = fs::remove_file(path.with_extension("sqlite3-wal"));
        let _ = fs::remove_file(path.with_extension("sqlite3-shm"));
    }

    #[test]
    fn latest_context_is_scoped_to_job_and_event_code() {
        let path = temporary_database_path();
        let store = EventStore::open(&path).unwrap();
        let mut first = sample_event("first decision");
        first.job_id = Some("job-a".to_owned());
        first.code = "recovery.disposition.changed".to_owned();
        first.context = serde_json::json!({"disposition": "manual"});
        store.append(first).unwrap();

        let mut unrelated = sample_event("other job");
        unrelated.job_id = Some("job-b".to_owned());
        unrelated.code = "recovery.disposition.changed".to_owned();
        unrelated.context = serde_json::json!({"disposition": "ready"});
        store.append(unrelated).unwrap();

        let mut second = sample_event("second decision");
        second.job_id = Some("job-a".to_owned());
        second.code = "recovery.disposition.changed".to_owned();
        second.context = serde_json::json!({"disposition": "manual", "reason": "source changed"});
        store.append(second).unwrap();

        assert_eq!(
            store
                .latest_context_for_job_code("job-a", "recovery.disposition.changed")
                .unwrap()
                .unwrap()["reason"],
            "source changed"
        );
        assert_eq!(
            store
                .latest_context_for_job_code("job-a", "another.code")
                .unwrap(),
            None
        );

        drop(store);
        let _ = fs::remove_file(&path);
        let _ = fs::remove_file(path.with_extension("sqlite3-wal"));
        let _ = fs::remove_file(path.with_extension("sqlite3-shm"));
    }

    #[test]
    fn concurrent_identical_job_events_are_appended_only_once() {
        use std::sync::{Arc, Barrier};

        let path = temporary_database_path();
        let store = Arc::new(EventStore::open(&path).unwrap());
        let barrier = Arc::new(Barrier::new(12));
        let workers = (0..12)
            .map(|_| {
                let store = Arc::clone(&store);
                let barrier = Arc::clone(&barrier);
                std::thread::spawn(move || {
                    let mut event = NewAuditEvent::new(
                        "WARN",
                        "recovery",
                        "recovery.disposition.changed",
                        "Recovery assessment changed",
                    );
                    event.job_id = Some("concurrent-job".to_owned());
                    event.context = serde_json::json!({
                        "disposition": "manual_intervention_required",
                        "reasons": ["source identity is unknown"]
                    });
                    barrier.wait();
                    store.append_if_context_changed_for_job_code(event).unwrap()
                })
            })
            .collect::<Vec<_>>();

        let inserted_count = workers
            .into_iter()
            .map(|worker| worker.join().unwrap())
            .filter(|inserted| *inserted)
            .count();
        assert_eq!(inserted_count, 1);
        let events = store.list_recent(20).unwrap();
        assert_eq!(
            events
                .iter()
                .filter(|event| {
                    event.job_id.as_deref() == Some("concurrent-job")
                        && event.code == "recovery.disposition.changed"
                })
                .count(),
            1
        );

        drop(store);
        let _ = fs::remove_file(&path);
        let _ = fs::remove_file(path.with_extension("sqlite3-wal"));
        let _ = fs::remove_file(path.with_extension("sqlite3-shm"));
    }

    #[test]
    fn atomic_job_event_records_only_meaningful_context_transitions_across_reopen() {
        let path = temporary_database_path();
        {
            let store = EventStore::open(&path).unwrap();
            let mut first = NewAuditEvent::new(
                "WARN",
                "recovery",
                "recovery.disposition.changed",
                "Recovery assessment changed",
            );
            first.job_id = Some("transition-job".to_owned());
            first.context = serde_json::json!({
                "disposition": "manual_intervention_required",
                "token": "first-secret"
            });
            assert!(store.append_if_context_changed_for_job_code(first).unwrap());

            let mut redacted_equivalent = NewAuditEvent::new(
                "WARN",
                "recovery",
                "recovery.disposition.changed",
                "Recovery assessment changed",
            );
            redacted_equivalent.job_id = Some("transition-job".to_owned());
            redacted_equivalent.context = serde_json::json!({
                "disposition": "manual_intervention_required",
                "token": "second-secret"
            });
            assert!(
                !store
                    .append_if_context_changed_for_job_code(redacted_equivalent)
                    .unwrap()
            );
        }

        {
            let store = EventStore::open(&path).unwrap();
            let mut changed = NewAuditEvent::new(
                "WARN",
                "recovery",
                "recovery.disposition.changed",
                "Recovery assessment changed",
            );
            changed.job_id = Some("transition-job".to_owned());
            changed.context = serde_json::json!({
                "disposition": "artifact_inspection_required"
            });
            assert!(
                store
                    .append_if_context_changed_for_job_code(changed.clone())
                    .unwrap()
            );
            assert!(
                !store
                    .append_if_context_changed_for_job_code(changed)
                    .unwrap()
            );

            let events = store.list_recent(10).unwrap();
            assert_eq!(events.len(), 2);
            assert_eq!(
                events[0].context["disposition"],
                "artifact_inspection_required"
            );
            assert_eq!(events[1].context["token"], "[REDACTED]");
        }

        let _ = fs::remove_file(&path);
        let _ = fs::remove_file(path.with_extension("sqlite3-wal"));
        let _ = fs::remove_file(path.with_extension("sqlite3-shm"));
    }

    #[test]
    fn newest_events_are_returned_first_and_query_limit_is_bounded() {
        let path = temporary_database_path();
        let store = EventStore::open(&path).unwrap();
        store.append(sample_event("first")).unwrap();
        store.append(sample_event("second")).unwrap();

        let events = store.list_recent(usize::MAX).unwrap();
        assert_eq!(events.len(), 2);
        assert!(events[0].sequence > events[1].sequence);

        drop(store);
        let _ = fs::remove_file(&path);
        let _ = fs::remove_file(path.with_extension("sqlite3-wal"));
        let _ = fs::remove_file(path.with_extension("sqlite3-shm"));
    }

    #[test]
    fn redacts_sensitive_context_fields_before_persistence() {
        let path = temporary_database_path();
        let store = EventStore::open(&path).unwrap();
        let mut event = sample_event("redaction test");
        event.context = serde_json::json!({
            "operation": "inventory",
            "api_token": "do-not-store",
            "nested": {"password": "also-do-not-store"}
        });
        store.append(event).unwrap();
        let events = store.list_recent(1).unwrap();
        assert_eq!(events[0].context["operation"], "inventory");
        assert_eq!(events[0].context["api_token"], "[REDACTED]");
        assert_eq!(events[0].context["nested"]["password"], "[REDACTED]");
        drop(store);
        let _ = fs::remove_file(&path);
        let _ = fs::remove_file(path.with_extension("sqlite3-wal"));
        let _ = fs::remove_file(path.with_extension("sqlite3-shm"));
    }

    #[cfg(unix)]
    #[test]
    fn database_open_rejects_symlinks_and_hardlinks_before_permission_changes() {
        use std::os::unix::fs::{PermissionsExt, symlink};

        let target = temporary_database_path();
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
    fn rejects_invalid_severity_and_oversized_context() {
        let path = temporary_database_path();
        let store = EventStore::open(&path).unwrap();

        let mut invalid = sample_event("invalid severity");
        invalid.severity = "NOTICE".to_owned();
        assert!(store.append(invalid).is_err());

        let mut oversized = sample_event("large context");
        oversized.context = serde_json::json!({"payload": "x".repeat(MAX_EVENT_CONTEXT_BYTES)});
        assert!(store.append(oversized).is_err());

        drop(store);
        let _ = fs::remove_file(&path);
        let _ = fs::remove_file(path.with_extension("sqlite3-wal"));
        let _ = fs::remove_file(path.with_extension("sqlite3-shm"));
    }
}
