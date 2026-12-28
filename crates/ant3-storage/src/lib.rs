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
pub const SCHEMA_VERSION: i64 = 56;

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
        let connection = self.lock()?;
        let body = connection
            .query_row("SELECT body FROM sessions WHERE id=?", [id], |r| {
                r.get::<_, String>(0)
            })
            .optional()?;
        body.map(|body| serde_json::from_str(&body))
            .transpose()
            .map_err(Into::into)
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

    /// Write a session into a host transaction that can also fence task inputs.
    pub(crate) fn save_session(
        tx: &Transaction<'_>,
        id: &str,
        expected_revision: u64,
        session: &Value,
    ) -> PResult<()> {
        let previous = tx
            .query_row("SELECT body FROM sessions WHERE id=?", [id], |r| {
                r.get::<_, String>(0)
            })
            .optional()?;
        let previous = previous
            .map(|body| serde_json::from_str::<Value>(&body))
            .transpose()?
            .unwrap_or_else(|| json!({}));
        if previous["revision"].as_u64().unwrap_or_default() != expected_revision {
            return Err(fault(409, "session_conflict"));
        }
        let mut saved = session.clone();
        saved["revision"] = json!(
            expected_revision
                .checked_add(1)
                .ok_or_else(|| fault(500, "session_revision_overflow"))?
        );
        let body = serde_json::to_string(&saved)?;
        tx.execute("INSERT INTO sessions(id,body) VALUES(?,?) ON CONFLICT(id) DO UPDATE SET body=excluded.body",params![id,body])?;
        Ok(())
    }
}

pub fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}
