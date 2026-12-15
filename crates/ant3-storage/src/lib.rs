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
mod migrations;
pub use error::{Fault, PResult};
pub const SCHEMA_VERSION: i64 = 45;
#[derive(Clone)]
pub struct Database(Arc<Mutex<Connection>>, Arc<Mutex<Option<PathBuf>>>, i64);
impl Database {
    pub fn open(path: &Path) -> PResult<Self> {
        let connection = Connection::open(path)?;
        connection.busy_timeout(std::time::Duration::from_secs(5))?;
        let version: i64 = connection.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        if version > SCHEMA_VERSION {
            return Err(fault(500, "database_version_unsupported"));
        }
        connection.execute_batch(include_str!("../migrations/sqlite/schema.sql"))?;
        connection.execute_batch(include_str!("../migrations/sqlite/board.sql"))?;
        connection.execute_batch(include_str!("../migrations/sqlite/traces.sql"))?;
        connection.execute_batch(include_str!("../migrations/sqlite/sources.sql"))?;
        if (21..24).contains(&version) {
            let has: bool = connection.query_row(
                "SELECT EXISTS(SELECT 1 FROM pragma_table_info('preset_experience') WHERE name='energy_spent')",
                [],
                |r| r.get(0),
            )?;
            if !has {
                connection.execute_batch(
                    "ALTER TABLE preset_experience ADD COLUMN energy_spent INTEGER NOT NULL DEFAULT 0;",
                )?;
            }
        }
        if (16..22).contains(&version) {
            let has: bool = connection.query_row(
                "SELECT EXISTS(SELECT 1 FROM pragma_table_info('board_tasks') WHERE name='verification')",
                [],
                |r| r.get(0),
            )?;
            if !has {
                connection
                    .execute_batch("ALTER TABLE board_tasks ADD COLUMN verification TEXT;")?;
            }
        }
        if version < 35 {
            let has_collaboration: bool = connection.query_row(
                "SELECT EXISTS(SELECT 1 FROM pragma_table_info('board_tasks') WHERE name='collaboration')",
                [],
                |row| row.get(0),
            )?;
            if !has_collaboration {
                connection.execute_batch(
                    "ALTER TABLE board_tasks ADD COLUMN collaboration INTEGER NOT NULL DEFAULT 1;",
                )?;
            }
        }
        if version < 4 {
            connection.execute_batch("BEGIN IMMEDIATE;
                INSERT OR IGNORE INTO fleets(id,preset_name,preset_version,snapshot,mode,desired_count,state,revision,created_at)
                SELECT fleet_id,preset_name,preset_version,snapshot,'finite',count(*),CASE WHEN sum(state!='terminated')=0 THEN 'completed' ELSE 'active' END,1,min(created_at) FROM instances GROUP BY fleet_id;
                INSERT OR IGNORE INTO fleet_slots(fleet_id,slot,generation,enabled,fulfilled,instance_id)
                SELECT fleet_id,row_number() OVER (PARTITION BY fleet_id ORDER BY created_at,id)-1,1,1,1,id FROM instances;
                COMMIT;")?;
        }
        Ok(Self(
            Arc::new(Mutex::new(connection)),
            Arc::new(Mutex::new(None)),
            version,
        ))
    }
    /// Upgrade the runtime schema and apply product data migrations atomically.
    pub fn upgrade(
        &self,
        apply_data_migrations: impl FnOnce(&Transaction<'_>, i64) -> PResult<()>,
    ) -> PResult<()> {
        self.immediate_transaction(|tx| {
            let version = tx.pragma_query_value(None, "user_version", |row| row.get(0))?;
            migrations::upgrade(tx, version)?;
            apply_data_migrations(tx, version)?;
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

#[test]
fn tool_executions_pair_parallel_receipts_without_reusing_a_later_retry() {
    let db = Database::open(Path::new(":memory:")).unwrap();
    db.upgrade(|_, _| Ok(())).unwrap();
    let conn = db.lock().unwrap();
    conn.execute_batch(r#"
        INSERT INTO events(subject,kind,at,body) VALUES
        ('r','execution.tool_started',1,'{"data":{"id":"a","name":"read"}}'),
        ('r','execution.tool_started',2,'{"data":{"id":"b","name":"skill_load","arguments":{"name":"animation"}}}'),
        ('r','execution.tool_completed',5,'{"data":{"call":{"id":"b"},"metrics":{"outcome":"returned","elapsed_ms":2}}}'),
        ('r','execution.tool_started',6,'{"data":{"id":"a","name":"read"}}'),
        ('r','execution.tool_completed',10,'{"data":{"call":{"id":"a"},"output":{"content":{"error":"missing"}}}}');
    "#).unwrap();
    let rows: String = conn.query_row(
        "SELECT group_concat(outcome || '/' || coalesce(skill,'-') || '/' || coalesce(elapsed_ms,'-') || '/' || estimated, ',' ORDER BY start_seq) FROM tool_executions",
        [], |row| row.get(0),
    ).unwrap();
    assert_eq!(rows, "incomplete/-/-/0,returned/animation/2/0,error/-/4/1");
}

#[test]
fn skill_executions_keep_availability_load_reuse_and_context_distinct() {
    let db = Database::open(Path::new(":memory:")).unwrap();
    db.upgrade(|_, _| Ok(())).unwrap();
    let conn = db.lock().unwrap();
    conn.execute_batch(r#"
        INSERT INTO events(subject,kind,at,body) VALUES
        ('r','execution.profile',1,'{"skills":["animation","review"],"skill_version":"1.1.0"}'),
        ('r','execution.tool_started',2,'{"data":{"id":"a","name":"skill_load","arguments":{"name":"animation"}}}'),
        ('r','execution.skill_loaded',3,'{"data":{"name":"animation","call_id":"a","revision":"rev1"}}'),
        ('r','execution.tool_completed',4,'{"data":{"call":{"id":"a"},"output":{"content":{"instructions":"private"}}}}'),
        ('r','execution.model_completed',5,'{"data":{"request_index":1,"skill_context":[{"name":"animation","call_id":"a"}]}}'),
        ('r','execution.tool_started',6,'{"data":{"id":"b","name":"skill_load","arguments":{"name":"animation"}}}'),
        ('r','execution.tool_completed',7,'{"data":{"call":{"id":"b"},"output":{"content":{"already_loaded":true}}}}'),
        ('r','execution.model_completed',8,'{"data":{"request_index":2,"skill_context":[{"name":"animation","call_id":"a"}]}}'),
        ('old','execution.tool_started',9,'{"data":{"id":"a","name":"skill_load","arguments":{"name":"missing"}}}'),
        ('old','execution.tool_completed',10,'{"data":{"call":{"id":"a"},"output":{"content":{"error":"unknown_skill"}}}}'),
        ('r','execution.tool_started',11,'{"data":{"id":"c","name":"skill_load","arguments":{"name":"review"}}}');
    "#).unwrap();
    let rows: String = conn.query_row(
        "SELECT group_concat(status || '/' || coalesce(revision,'-') || '/' || coalesce(context_rounds,'-'), ',' ORDER BY start_seq) FROM skill_executions",
        [], |row| row.get(0),
    ).unwrap();
    assert_eq!(rows, "loaded/rev1/2,reused/-/0,error/-/-,incomplete/-/-");
    let available: i64 = conn.query_row("SELECT count(*) FROM skill_availability", [], |row| row.get(0)).unwrap();
    assert_eq!(available, 2);
}
