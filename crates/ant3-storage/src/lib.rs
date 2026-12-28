use crate::error::*;
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard},
};

pub mod database;
pub mod error;
pub mod plugin_domains;
pub mod registry;
pub mod repositories;
mod source_terms;
pub use error::{Fault, PResult};
pub const SCHEMA_VERSION: i64 = 57;

const MIGRATIONS: &[(i64, &str)] = &[
    (20, include_str!("../migrations/sqlite/upgrade-20.sql")),
    (22, include_str!("../migrations/sqlite/upgrade-22.sql")),
    (30, include_str!("../migrations/sqlite/upgrade-30.sql")),
    (31, include_str!("../migrations/sqlite/upgrade-31.sql")),
    (32, include_str!("../migrations/sqlite/upgrade-32.sql")),
    (33, include_str!("../migrations/sqlite/upgrade-33.sql")),
    (34, include_str!("../migrations/sqlite/upgrade-34.sql")),
    (38, include_str!("../migrations/sqlite/upgrade-38.sql")),
    (40, include_str!("../migrations/sqlite/upgrade-40.sql")),
    (43, include_str!("../migrations/sqlite/upgrade-43.sql")),
    (45, include_str!("../migrations/sqlite/upgrade-45.sql")),
    (46, include_str!("../migrations/sqlite/upgrade-46.sql")),
    (47, include_str!("../migrations/sqlite/upgrade-47.sql")),
    (48, include_str!("../migrations/sqlite/upgrade-48.sql")),
    (49, include_str!("../migrations/sqlite/upgrade-49.sql")),
    (51, include_str!("../migrations/sqlite/upgrade-51.sql")),
    (52, include_str!("../migrations/sqlite/upgrade-52.sql")),
    (53, include_str!("../migrations/sqlite/upgrade-53.sql")),
    (54, include_str!("../migrations/sqlite/upgrade-54.sql")),
    (55, include_str!("../migrations/sqlite/upgrade-55.sql")),
    (56, include_str!("../migrations/sqlite/upgrade-56.sql")),
    (57, include_str!("../migrations/sqlite/upgrade-57.sql")),
];
#[derive(Clone)]
pub struct Database(Arc<Mutex<Connection>>, Arc<Mutex<Option<PathBuf>>>, i64);
impl Database {
    pub fn queue_direct_run(
        &self,
        instance: &str,
        input: &str,
        key: &str,
        run: &str,
    ) -> PResult<serde_json::Value> {
        self.immediate_transaction(|tx| {
            repositories::direct::queue_direct_tx(tx, instance, input, key, run, now())
        })
    }

    pub fn open(path: &Path) -> PResult<Self> {
        let connection = Connection::open(path)?;
        connection.busy_timeout(std::time::Duration::from_secs(5))?;
        // Keep committed tool receipts durable even if the host loses power.
        connection.pragma_update(None, "synchronous", "FULL")?;
        let version: i64 = connection.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        let has_existing_schema: bool = connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table')",
            [],
            |row| row.get(0),
        )?;
        if version > SCHEMA_VERSION {
            return Err(fault(500, "database_version_unsupported"));
        }
        connection.execute_batch(include_str!("../migrations/sqlite/schema.sql"))?;
        connection.execute_batch(include_str!("../migrations/sqlite/board.sql"))?;
        connection.execute_batch(include_str!("../migrations/sqlite/traces.sql"))?;
        connection.execute_batch(include_str!("../migrations/sqlite/sources.sql"))?;
        connection.execute_batch(include_str!("../migrations/sqlite/cli.sql"))?;
        connection.execute_batch(include_str!("../migrations/sqlite/link.sql"))?;
        connection.execute_batch(include_str!("../migrations/sqlite/workshop.sql"))?;
        connection.execute_batch(include_str!("../migrations/sqlite/remote_worker.sql"))?;
        connection.execute_batch(include_str!("../migrations/sqlite/telemetry.sql"))?;
        connection.execute_batch(include_str!("../migrations/sqlite/desktop.sql"))?;
        if version == 0 && !has_existing_schema {
            connection.pragma_update(None, "user_version", SCHEMA_VERSION)?;
        }
        Ok(Self(
            Arc::new(Mutex::new(connection)),
            Arc::new(Mutex::new(None)),
            version,
        ))
    }
    /// Apply Storage-owned structural migrations and finalize the schema
    /// version atomically.
    pub fn upgrade(&self) -> PResult<()> {
        self.immediate_transaction(|tx| {
            let version: i64 = tx.pragma_query_value(None, "user_version", |row| row.get(0))?;
            for (target, script) in MIGRATIONS {
                if version < *target {
                    tx.execute_batch(script)?;
                }
            }
            tx.execute_batch(include_str!("../migrations/sqlite/post_schema.sql"))?;
            tx.execute_batch(include_str!("../migrations/sqlite/tool_executions.sql"))?;
            repositories::sources::backfill_index(tx)?;
            tx.pragma_update(None, "user_version", SCHEMA_VERSION)?;
            Ok(())
        })
    }
    pub fn previous_version(&self) -> i64 {
        self.2
    }
    pub fn set_workspace_root(&self, root: &Path) -> PResult<()> {
        std::fs::create_dir_all(root).map_err(|_| fault(500, "workspace_root_unavailable"))?;
        let root = root
            .canonicalize()
            .map_err(|_| fault(500, "workspace_root_unavailable"))?;
        *self
            .1
            .lock()
            .map_err(|_| fault(500, "storage_lock_poisoned"))? = Some(root);
        Ok(())
    }
    pub fn workspace_root(&self) -> PResult<PathBuf> {
        self.1
            .lock()
            .map_err(|_| fault(500, "storage_lock_poisoned"))?
            .clone()
            .ok_or_else(|| fault(409, "workspace_not_configured"))
    }
    pub(crate) fn lock(&self) -> PResult<MutexGuard<'_, Connection>> {
        self.0
            .lock()
            .map_err(|_| fault(500, "storage_lock_poisoned"))
    }
    pub(crate) fn transaction<T>(&self, f: impl FnOnce(&Transaction<'_>) -> PResult<T>) -> PResult<T> {
        self.transaction_with_behavior(TransactionBehavior::Deferred, f)
    }
    pub(crate) fn immediate_transaction<T>(
        &self,
        f: impl FnOnce(&Transaction<'_>) -> PResult<T>,
    ) -> PResult<T> {
        self.transaction_with_behavior(TransactionBehavior::Immediate, f)
    }
    fn transaction_with_behavior<T>(
        &self,
        behavior: TransactionBehavior,
        f: impl FnOnce(&Transaction<'_>) -> PResult<T>,
    ) -> PResult<T> {
        let mut connection = self.lock()?;
        let tx = connection.transaction_with_behavior(behavior)?;
        let value = f(&tx)?;
        tx.commit()?;
        Ok(value)
    }
}
impl Database {
    pub fn load_session_json(&self, id: &str) -> PResult<Option<Value>> {
        self.transaction(|tx| Self::load_session_json_tx(tx, id))
    }

    pub(crate) fn load_session_json_tx(tx: &Transaction<'_>, id: &str) -> PResult<Option<Value>> {
        if let Some((revision, header)) = tx
            .query_row(
                "SELECT revision,header FROM session_headers WHERE id=?",
                [id],
                |row| Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?)),
            )
            .optional()?
        {
            let header: Value = serde_json::from_str(&header)?;
            let mut statement =
                tx.prepare("SELECT body FROM session_events WHERE session_id=? ORDER BY idx")?;
            let rows = statement.query_map([id], |row| row.get::<_, String>(0))?;
            let mut events = Vec::new();
            for row in rows {
                events.push(serde_json::from_str::<Value>(&row?)?);
            }
            return Ok(Some(Self::reconstruct_session_json(
                header, revision, events,
            )?));
        }
        let body = tx
            .query_row("SELECT body FROM sessions WHERE id=?", [id], |r| {
                r.get::<_, String>(0)
            })
            .optional()?;
        body.map(|body| serde_json::from_str(&body))
            .transpose()
            .map_err(Into::into)
    }

    fn session_event_count_tx(tx: &Transaction<'_>, id: &str) -> PResult<usize> {
        let last: Option<i64> = tx.query_row(
            "SELECT max(idx) FROM session_events WHERE session_id=?",
            [id],
            |row| row.get(0),
        )?;
        Ok(last.map_or(0, |value| (value + 1) as usize))
    }

    fn session_header_json(session: &Value) -> PResult<String> {
        let mut header = session
            .as_object()
            .cloned()
            .ok_or_else(|| fault(500, "session_storage"))?;
        for key in [
            "revision",
            "events",
            "turns",
            "requests",
            "dispatches",
            "inputs",
            "completed",
            "active_run",
            "active_delivery",
            "active_start",
            "compaction",
        ] {
            header.remove(key);
        }
        Ok(serde_json::to_string(&Value::Object(header))?)
    }

    fn reconstruct_session_json(
        header: Value,
        revision: i64,
        events: Vec<Value>,
    ) -> PResult<Value> {
        let mut object = match header {
            Value::Object(map) => map,
            _ => return Err(fault(500, "session_storage")),
        };
        let mut turns = Vec::new();
        let mut requests = Vec::new();
        let mut dispatches = Vec::new();
        let mut inputs = serde_json::Map::new();
        let mut completed = serde_json::Map::new();
        let mut active_run = Value::Null;
        let mut active_delivery = Value::Null;
        let mut active_start = Value::from(0);
        let mut compaction = Value::Null;
        let mut stored = Vec::with_capacity(events.len());
        for event in events {
            if let Some(items) = event.get("turns").and_then(Value::as_array) {
                turns.extend(items.iter().cloned());
            }
            if let Some(items) = event.get("requests").and_then(Value::as_array) {
                requests.extend(items.iter().cloned());
            }
            if let Some(items) = event.get("dispatches").and_then(Value::as_array) {
                dispatches.extend(items.iter().cloned());
            }
            if let Some(items) = event.get("inputs").and_then(Value::as_object) {
                for (key, value) in items {
                    inputs.insert(key.clone(), value.clone());
                }
            }
            if let Some(items) = event.get("completed").and_then(Value::as_object) {
                for (key, value) in items {
                    completed.insert(key.clone(), value.clone());
                }
            }
            if let Some(value) = event.get("active_run") {
                active_run = value.clone();
            }
            if let Some(value) = event.get("active_delivery") {
                active_delivery = value.clone();
            }
            if let Some(value) = event.get("active_start") {
                active_start = value.clone();
            }
            if let Some(value) = event.get("compaction") {
                compaction = value.clone();
            }
            stored.push(event);
        }
        object.insert("events".into(), Value::Array(stored));
        object.insert("turns".into(), Value::Array(turns));
        object.insert("requests".into(), Value::Array(requests));
        object.insert("dispatches".into(), Value::Array(dispatches));
        object.insert("inputs".into(), Value::Object(inputs));
        object.insert("completed".into(), Value::Object(completed));
        object.insert("active_run".into(), active_run);
        object.insert("active_delivery".into(), active_delivery);
        object.insert("active_start".into(), active_start);
        object.insert("compaction".into(), compaction);
        object.insert("revision".into(), json!(revision));
        Ok(Value::Object(object))
    }

    pub fn save_session_fenced(
        &self,
        id: &str,
        expected_revision: u64,
        session: &Value,
        lease: Option<&ant3_plugin_api::lease::RunLease>,
    ) -> PResult<()> {
        self.immediate_transaction(|tx| {
            let check_lease = || -> PResult<()> {
                let Some(lease) = lease else { return Ok(()) };
                let Some((_, dispatched)) = crate::repositories::leases::lease_owner_tx(
                    tx,
                    &lease.run_id,
                    &lease.worker_id,
                    lease.generation,
                    &lease.token,
                    now(),
                )?
                else {
                    return Err(fault(409, "run_lease_lost"));
                };
                if !dispatched {
                    return Err(fault(409, "run_dispatch_required"));
                }
                Ok(())
            };
            check_lease()?;
            Self::save_session(tx, id, expected_revision, session)?;
            check_lease()
        })
    }

    /// Append new sealed session events and advance the revision fence.
    /// Existing legacy `sessions` rows are converted on their first save.
    pub(crate) fn save_session(
        tx: &Transaction<'_>,
        id: &str,
        expected_revision: u64,
        session: &Value,
    ) -> PResult<()> {
        let revision = expected_revision
            .checked_add(1)
            .ok_or_else(|| fault(500, "session_revision_overflow"))?;
        let events = session
            .get("events")
            .and_then(Value::as_array)
            .ok_or_else(|| fault(400, "session_storage"))?;
        let header = Self::session_header_json(session)?;
        let existing_revision = tx
            .query_row(
                "SELECT revision FROM session_headers WHERE id=?",
                [id],
                |row| row.get::<_, i64>(0),
            )
            .optional()?;
        let (expected_prefix, insert_from, legacy_previous) = if let Some(stored) = existing_revision
        {
            if stored as u64 != expected_revision {
                return Err(fault(409, "session_conflict"));
            }
            let count = Self::session_event_count_tx(tx, id)?;
            (count, count, None)
        } else {
            let legacy = tx
                .query_row("SELECT body FROM sessions WHERE id=?", [id], |r| {
                    r.get::<_, String>(0)
                })
                .optional()?;
            match legacy {
                Some(body) => {
                    let previous: Value = serde_json::from_str(&body)?;
                    if previous["revision"].as_u64().unwrap_or_default() != expected_revision {
                        return Err(fault(409, "session_conflict"));
                    }
                    let previous_events = previous
                        .get("events")
                        .and_then(Value::as_array)
                        .map(Vec::as_slice)
                        .unwrap_or(&[]);
                    (
                        previous_events.len(),
                        0,
                        Some(previous_events.to_vec()),
                    )
                }
                None => {
                    if expected_revision != 0 {
                        return Err(fault(409, "session_conflict"));
                    }
                    (0, 0, None)
                }
            }
        };
        if events.len() < expected_prefix {
            return Err(fault(409, "session_history_rewritten"));
        }
        if let Some(previous) = legacy_previous {
            let same = previous
                .iter()
                .zip(events.iter().take(previous.len()))
                .all(|(stored, incoming)| stored == incoming);
            if !same {
                return Err(fault(409, "session_history_rewritten"));
            }
        }
        if existing_revision.is_some() {
            let changed = tx.execute(
                "UPDATE session_headers SET revision=?,header=?,updated_at=?
                 WHERE id=? AND revision=?",
                params![revision as i64, header, now(), id, expected_revision as i64],
            )?;
            if changed == 0 {
                return Err(fault(409, "session_conflict"));
            }
        } else {
            tx.execute(
                "INSERT INTO session_headers(id,revision,header,updated_at) VALUES(?,?,?,?)",
                params![id, revision as i64, header, now()],
            )?;
            tx.execute("DELETE FROM sessions WHERE id=?", [id])?;
        }
        if insert_from < events.len() {
            let mut statement =
                tx.prepare("INSERT INTO session_events(session_id,idx,body) VALUES(?,?,?)")?;
            for (offset, event) in events[insert_from..].iter().enumerate() {
                statement.execute(params![
                    id,
                    (insert_from + offset) as i64,
                    serde_json::to_string(event)?
                ])?;
            }
        }
        Ok(())
    }
}

pub fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}
