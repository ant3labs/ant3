use crate::{
    domain::*,
    scheduling::leases::{RunLease, require_dispatched_lease},
};
use ant3::{
    Result as HResult,
    session::{Session, SessionStore},
};
use rusqlite::{Connection, Transaction, params};
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard},
};

#[derive(Clone)]
pub struct Store {
    database: ant3_storage::Database,
    execution_lease: Option<Arc<RunLease>>,
    pub(crate) workspace_writes: Arc<Mutex<()>>,
    pub(crate) web_pages: Arc<Mutex<crate::board::PageCache>>,
    pub(crate) startup_models: Arc<std::collections::BTreeMap<String, Arc<ant3_models::Provider>>>,
    pub(super) model_services: Arc<Mutex<(u64, ant3_models::Models)>>,
    shell_cwd: Option<Arc<Path>>,
    imported_history_path: Arc<Path>,
}

pub use super::model_services::ModelServiceInput;

impl Store {
    pub fn open(path: &Path) -> PResult<Self> {
        let database = ant3_storage::Database::open(path)?;
        database.upgrade(super::migrations::apply)?;
        let models = database.transaction(|tx| {
            // Each publisher reports its own cumulative counters. Never export this view.
            tx.execute_batch("CREATE TEMP TABLE workshop_experience(
                device TEXT, preset_name TEXT, preset_version TEXT, successes INTEGER,
                failures INTEGER, energy_spent INTEGER, PRIMARY KEY(device,preset_name,preset_version));
                CREATE TEMP VIEW swarm_experience AS
                SELECT preset_name,preset_version,sum(successes) successes,sum(failures) failures,
                  sum(energy_spent) energy_spent FROM (
                    SELECT preset_name,preset_version,successes,failures,energy_spent FROM preset_experience
                    UNION ALL SELECT preset_name,preset_version,successes,failures,energy_spent FROM workshop_experience
                ) GROUP BY preset_name,preset_version;")?;
            super::model_services::load(tx)
        })?;
        Ok(Self {
            database,
            execution_lease: None,
            workspace_writes: Arc::default(),
            web_pages: Arc::default(),
            startup_models: Arc::default(),
            model_services: Arc::new(Mutex::new((0, models))),
            shell_cwd: None,
            imported_history_path: path.into(),
        })
    }
    pub fn set_workspace_root(&self, root: &Path) -> PResult<()> {
        self.database.set_workspace_root(root)
    }

    pub fn set_shell_cwd(&mut self, cwd: PathBuf) {
        self.shell_cwd = Some(cwd.into());
    }

    pub fn shell_cwd(&self) -> Option<&Path> {
        self.shell_cwd.as_deref()
    }

    pub fn set_imported_history_path(&mut self, path: PathBuf) {
        self.imported_history_path = path.into();
    }

    pub(crate) fn imported_history_path(&self) -> &Path {
        &self.imported_history_path
    }

    pub fn workspace_root(&self) -> PResult<PathBuf> {
        self.database.workspace_root()
    }
    pub fn memory() -> PResult<Self> {
        Self::open(Path::new(":memory:"))
    }
    pub(crate) fn lock(&self) -> PResult<MutexGuard<'_, Connection>> {
        self.database.lock()
    }
    /// Bind the execution's Store and tool clones to its dispatch lease.
    pub fn for_execution(&self, lease: RunLease) -> Self {
        let mut store = self.clone();
        store.execution_lease = Some(Arc::new(lease));
        store
    }

    fn execution_transaction<T>(
        &self,
        tx: &Transaction<'_>,
        f: impl FnOnce(&Transaction<'_>) -> PResult<T>,
    ) -> PResult<T> {
        if let Some(lease) = &self.execution_lease {
            require_dispatched_lease(tx, lease)?;
            let value = f(tx)?;
            require_dispatched_lease(tx, lease)?;
            Ok(value)
        } else {
            f(tx)
        }
    }

    pub fn transaction<T>(&self, f: impl FnOnce(&Transaction<'_>) -> PResult<T>) -> PResult<T> {
        self.database.transaction(|tx| self.execution_transaction(tx, f))
    }
    pub(crate) fn board_transaction<T>(
        &self,
        f: impl FnOnce(&Transaction<'_>) -> PResult<T>,
    ) -> PResult<T> {
        self.database.immediate_transaction(|tx| self.execution_transaction(tx, f))
    }

    pub fn list(&self, table: &str) -> PResult<Vec<Value>> {
        let connection = self.lock()?;
        let sql = match table {
            "presets" => {
                "SELECT json_object('name',name,'version',version,'definition',json(body),'configuration',json((SELECT value FROM settings WHERE key='preset-configuration:' || name || '@' || version)),'created_at',created_at) FROM presets WHERE retired=0 ORDER BY CASE WHEN (name='queen-ant' AND version='2.0.0') OR (name IN ('worker-ant','soldier-ant') AND version='1.0.0') THEN 0 ELSE 1 END,created_at DESC LIMIT ?"
            }
            "plugins" => {
                "SELECT json_object('id',id,'version',version,'definition',json(body),'digest',digest,'created_at',created_at) FROM plugins WHERE kind='prompt-bundle' ORDER BY created_at DESC LIMIT ?"
            }
            "instances" => {
                "SELECT json_object('id',id,'fleet_id',fleet_id,'preset_name',preset_name,'preset_version',preset_version,'state',state,'created_at',created_at,'snapshot',json(snapshot),'expires_at',expires_at,'slot',slot,'generation',generation) FROM instances ORDER BY (state != 'terminated') DESC,created_at DESC,id LIMIT ?"
            }
            "runs" => {
                "SELECT json_object('id',id,'instance_id',instance_id,'state',state,'input',input,'report',json(report),'created_at',created_at,'started_at',started_at,'finished_at',finished_at) FROM runs ORDER BY created_at DESC,rowid DESC LIMIT ?"
            }
            _ => return Err(fault(404, "collection_not_found")),
        };
        let limit = if table == "runs" {
            crate::limits::SNAPSHOT_RUNS
        } else {
            crate::limits::SNAPSHOT_COLLECTION
        };
        let mut stmt = connection.prepare(sql)?;
        let rows = stmt
            .query_map([limit], |r| r.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        rows.into_iter()
            .map(|body| Ok(serde_json::from_str(&body)?))
            .collect()
    }
    pub fn events(&self, after: i64) -> PResult<Vec<Value>> {
        let connection = self.lock()?;
        let mut stmt = connection.prepare(
            "SELECT seq,kind,subject,body,at FROM events WHERE ledger_internal=0 AND seq>? ORDER BY seq LIMIT 200",
        )?;
        let rows = stmt
            .query_map([after], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, i64>(4)?,
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        rows.into_iter().map(|(seq,kind,subject,body,at)|Ok(json!({"seq":seq,"kind":kind,"subject":subject,"data":serde_json::from_str::<Value>(&body)?,"at":at}))).collect()
    }
    pub fn latest_events(&self, limit: i64) -> PResult<Vec<Value>> {
        let connection = self.lock()?;
        let mut stmt = connection.prepare(
            "SELECT seq,kind,subject,body,at FROM events WHERE ledger_internal=0 ORDER BY seq DESC LIMIT ?",
        )?;
        let mut rows = stmt
            .query_map([limit], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, i64>(4)?,
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        rows.reverse();
        rows.into_iter().map(|(seq,kind,subject,body,at)|Ok(json!({"seq":seq,"kind":kind,"subject":subject,"data":serde_json::from_str::<Value>(&body)?,"at":at}))).collect()
    }
    pub fn record(&self, kind: &str, subject: &str, body: Value) -> PResult<()> {
        // Acquire the writer before reading the worker lease. A deferred
        // transaction cannot upgrade a stale WAL snapshot after another commit.
        self.board_transaction(|tx| event(tx, kind, subject, body))
    }
}
pub(crate) fn event(tx: &Transaction<'_>, kind: &str, subject: &str, body: Value) -> PResult<()> {
    tx.execute(
        "INSERT INTO events(kind,subject,body,at) VALUES(?,?,?,?)",
        params![kind, subject, body.to_string(), now()],
    )?;
    Ok(())
}

pub(crate) fn ledger_event(
    tx: &Transaction<'_>, kind: &str, root: &str, run: Option<&str>, body: Value, at: i64,
) -> PResult<bool> {
    Ok(tx.execute(
        "INSERT INTO events(kind,subject,body,at,ledger_root_id,ledger_run_id)
         VALUES(?1,?2,?3,?4,?2,?5) ON CONFLICT DO NOTHING",
        params![kind, root, body.to_string(), at, run],
    )? == 1)
}

#[async_trait::async_trait]
impl SessionStore for Store {
    async fn load(&self, id: &str) -> HResult<Session> {
        self.database.load(id).await
    }
    async fn save(&self, id: &str, expected_revision: u64, session: &Session) -> HResult<()> {
        self.board_transaction(|tx| {
            ant3_storage::Database::save_session(tx, id, expected_revision, session)
                .map_err(|error| fault(409, &error.code))
        })
        .map_err(session_error)
    }
}

pub(crate) fn session_error(error: Fault) -> ant3::Error {
    ant3::Error::new(if error.0 == 409 { error.1.as_str() } else { "session_storage" })
}
