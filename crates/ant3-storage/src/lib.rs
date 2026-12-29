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
pub const SCHEMA_VERSION: i64 = 64;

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
    (58, include_str!("../migrations/sqlite/upgrade-58.sql")),
    (59, include_str!("../migrations/sqlite/upgrade-59.sql")),
    (60, include_str!("../migrations/sqlite/upgrade-60.sql")),
    (61, include_str!("../migrations/sqlite/upgrade-61.sql")),
    (62, include_str!("../migrations/sqlite/upgrade-62.sql")),
    (63, include_str!("../migrations/sqlite/upgrade-63.sql")),
    (64, include_str!("../migrations/sqlite/upgrade-64.sql")),
];
#[derive(Clone)]
pub struct Database(Arc<Mutex<Connection>>, Arc<Mutex<Option<PathBuf>>>, i64);
impl Database {
    pub fn queue_direct_run(
        &self,
        instance: &str,
        input: repositories::direct::DirectInput<'_>,
        key: &str,
        run: &str,
        conversation: Option<(&str, usize)>,
    ) -> PResult<serde_json::Value> {
        self.immediate_transaction(|tx| {
            repositories::direct::queue_direct_tx(tx, instance, input, key, run, now(), conversation)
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
        connection.execute_batch(include_str!("../migrations/sqlite/workshop_conversation.sql"))?;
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
        let (headers, events) = Self::session_tables(tx, id)?;
        let Some((revision, header)) = tx
            .query_row(
                &format!("SELECT revision,header FROM {headers} WHERE id=? AND header IS NOT NULL"),
                [id],
                |row| Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?)),
            )
            .optional()?
        else {
            return Ok(None);
        };
        let header: Value = serde_json::from_str(&header)?;
        let mut statement = tx.prepare(&format!(
            "SELECT body FROM {events} WHERE session_id=? ORDER BY idx"
        ))?;
        let rows = statement.query_map([id], |row| row.get::<_, String>(0))?;
        let mut events = Vec::new();
        for row in rows {
            events.push(serde_json::from_str::<Value>(&row?)?);
        }
        Ok(Some(Self::reconstruct_session_json(
            header, revision, events,
        )?))
    }

    fn session_tables(tx: &Transaction<'_>, id: &str) -> PResult<(&'static str, &'static str)> {
        let workshop: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM workshop_sessions WHERE id=?)",
            [id],
            |row| row.get(0),
        )?;
        Ok(if workshop {
            ("workshop_sessions", "workshop_session_events")
        } else {
            ("session_headers", "session_events")
        })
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
        header: &Value,
        events_from: usize,
        events: &[Value],
        lease: Option<&ant3_plugin_api::lease::RunLease>,
    ) -> PResult<()> {
        let started = std::time::Instant::now();
        let sampled_at = now();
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
            let bytes = Self::save_session_delta(
                tx,
                id,
                expected_revision,
                header,
                events_from,
                events,
            )?;
            check_lease()?;
            let duration_ms = started.elapsed().as_millis().min(i64::MAX as u128) as i64;
            tx.execute(
                "INSERT INTO checkpoint_samples(at,duration_ms,bytes) VALUES(?,?,?)",
                params![
                    sampled_at,
                    duration_ms,
                    bytes.min(i64::MAX as usize) as i64
                ],
            )?;
            tx.execute(
                "DELETE FROM checkpoint_samples WHERE seq <= (
                   SELECT seq FROM checkpoint_samples ORDER BY seq DESC LIMIT 1 OFFSET 2000
                 )",
                [],
            )?;
            Ok(())
        })
    }

    /// Append new sealed session events and advance the revision fence.
    pub(crate) fn save_session_delta(
        tx: &Transaction<'_>,
        id: &str,
        expected_revision: u64,
        header: &Value,
        events_from: usize,
        events: &[Value],
    ) -> PResult<usize> {
        let revision = expected_revision
            .checked_add(1)
            .ok_or_else(|| fault(500, "session_revision_overflow"))?;
        if !header.is_object() {
            return Err(fault(400, "session_storage"));
        }
        let header = serde_json::to_string(header)?;
        let mut bytes = header.len();
        let (headers, event_table) = Self::session_tables(tx, id)?;
        let existing_revision = tx
            .query_row(
                &format!("SELECT revision FROM {headers} WHERE id=?"),
                [id],
                |row| row.get::<_, i64>(0),
            )
            .optional()?;
        let stored_events = if let Some(stored) = existing_revision {
            if stored as u64 != expected_revision {
                return Err(fault(409, "session_conflict"));
            }
            tx.query_row(
                &format!("SELECT coalesce(max(idx)+1,0) FROM {event_table} WHERE session_id=?"),
                [id],
                |row| row.get::<_, usize>(0),
            )?
        } else {
            if expected_revision != 0 {
                return Err(fault(409, "session_conflict"));
            }
            0
        };
        if events_from != stored_events {
            return Err(fault(409, "session_history_rewritten"));
        }
        if existing_revision.is_some() {
            let changed = tx.execute(
                &format!("UPDATE {headers} SET revision=?,header=?,updated_at=?
                          WHERE id=? AND revision=?"),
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
        }
        if !events.is_empty() {
            let mut statement = tx.prepare(&format!(
                "INSERT INTO {event_table}(session_id,idx,body) VALUES(?,?,?)"
            ))?;
            for (offset, event) in events.iter().enumerate() {
                let body = serde_json::to_string(event)?;
                bytes = bytes.saturating_add(body.len());
                statement.execute(params![
                    id,
                    (events_from + offset) as i64,
                    body
                ])?;
            }
        }
        Ok(bytes)
    }
}

pub fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}
