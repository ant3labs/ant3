use crate::error::*;
use ant3::{
    Error, Result as HResult,
    session::{Session, SessionStore},
};
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard},
};

pub mod database;
pub mod error;
pub mod repositories;
pub mod registry;
pub use error::{Fault, PResult};
pub const SCHEMA_VERSION: i64 = 46;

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
    pub fn lock(&self) -> PResult<MutexGuard<'_, Connection>> {
        self.0
            .lock()
            .map_err(|_| fault(500, "storage_lock_poisoned"))
    }
    pub fn transaction<T>(&self, f: impl FnOnce(&Transaction<'_>) -> PResult<T>) -> PResult<T> {
        self.transaction_with_behavior(TransactionBehavior::Deferred, f)
    }
    pub fn immediate_transaction<T>(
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
#[async_trait::async_trait]
impl SessionStore for Database {
    async fn load(&self, id: &str) -> HResult<Session> {
        let connection = self.lock().map_err(|_| Error::new("session_storage"))?;
        let body = connection
            .query_row("SELECT body FROM sessions WHERE id=?", [id], |r| {
                r.get::<_, String>(0)
            })
            .optional()
            .map_err(|_| Error::new("session_storage"))?;
        let session = body
            .map(|s| serde_json::from_str::<Session>(&s))
            .transpose()
            .map_err(|_| Error::new("session_storage"))?
            .unwrap_or_default();
        session.ensure_supported()?;
        Ok(session)
    }
    async fn save(&self, id: &str, expected_revision: u64, session: &Session) -> HResult<()> {
        let mut connection = self.lock().map_err(|_| Error::new("session_storage"))?;
        let tx = connection
            .transaction()
            .map_err(|_| Error::new("session_storage"))?;
        Self::save_session(&tx, id, expected_revision, session)?;
        tx.commit().map_err(|_| Error::new("session_storage"))?;
        Ok(())
    }
}

impl Database {
    pub fn save_session_fenced(
        &self,
        id: &str,
        expected_revision: u64,
        session: &Session,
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
                )? else {
                    return Err(fault(409, "run_lease_lost"));
                };
                if !dispatched {
                    return Err(fault(409, "run_dispatch_required"));
                }
                Ok(())
            };
            check_lease()?;
            Self::save_session(tx, id, expected_revision, session)
                .map_err(|error| fault(if error.code == "session_conflict" { 409 } else { 500 }, &error.code))?;
            check_lease()
        })
    }

    /// Write a session into a host transaction that can also fence task inputs.
    pub fn save_session(
        tx: &Transaction<'_>,
        id: &str,
        expected_revision: u64,
        session: &Session,
    ) -> HResult<()> {
        let previous = tx
            .query_row("SELECT body FROM sessions WHERE id=?", [id], |r| {
                r.get::<_, String>(0)
            })
            .optional()
            .map_err(|_| Error::new("session_storage"))?;
        let previous = previous
            .map(|body| serde_json::from_str::<Session>(&body))
            .transpose()
            .map_err(|_| Error::new("session_storage"))?
            .unwrap_or_default();
        previous.ensure_supported()?;
        session.ensure_supported()?;
        if previous.revision != expected_revision {
            return Err(Error::new("session_conflict"));
        }
        let mut saved = session.clone();
        saved.seal()?;
        saved.validate_append(&previous)?;
        saved.revision = expected_revision
            .checked_add(1)
            .ok_or_else(|| Error::new("session_revision_overflow"))?;
        let body = serde_json::to_string(&saved).map_err(|_| Error::new("session_storage"))?;
        tx.execute("INSERT INTO sessions(id,body) VALUES(?,?) ON CONFLICT(id) DO UPDATE SET body=excluded.body",params![id,body]).map_err(|_|Error::new("session_storage"))?;
        Ok(())
    }
}

pub fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}
