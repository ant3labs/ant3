//! Persistence for the native desktop clients, sharing the existing ant3.db.
use anyhow::{Context as _, Result};
use rusqlite::{
    Connection, OpenFlags, OptionalExtension as _, Transaction, TransactionBehavior, params,
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
    time::Duration,
};

mod migration;

#[derive(Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    Local,
    #[default]
    External,
}

#[derive(Deserialize)]
pub struct ConnectionConfig {
    #[serde(default)]
    pub mode: Mode,
    pub data_dir: Option<PathBuf>,
    pub port: Option<u16>,
    pub codex_config_dir: Option<PathBuf>,
    pub model: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq, Deserialize)]
pub enum TranscriptRow {
    Archived(i64),
    Request,
    Activity(i64),
    Result,
}

impl Ord for TranscriptRow {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        // A restored previous reply uses the negated sequence of the following input.
        let key = |row: &Self| match row {
            Self::Archived(at) => (0, at.unsigned_abs(), false),
            Self::Request => (1, 0, false),
            Self::Activity(seq) => (2, seq.unsigned_abs(), *seq >= 0),
            Self::Result => (3, 0, false),
        };
        key(self).cmp(&key(other))
    }
}

impl PartialOrd for TranscriptRow {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

pub type ReadingPositions = BTreeMap<String, (TranscriptRow, f32)>;
pub const ONBOARDING_COMPLETE: &str = "onboarding_complete";

#[derive(Clone)]
pub struct QueuedTask {
    pub execution_device: Option<String>,
    pub id: String,
    pub source: String,
    pub created_at: i64,
    pub title: String,
    pub instructions: String,
    pub error: Option<String>,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct LinkedEnvironment {
    pub id: String,
    pub name: String,
    pub endpoint: String,
    pub token: String,
    pub enabled: bool,
    pub routes: Vec<String>,
    pub host_id: Option<String>,
}

#[derive(Serialize)]
pub struct ImportedSession {
    pub source: String,
    pub id: String,
    pub project: String,
    pub title: String,
}

#[derive(Serialize, Deserialize)]
pub struct ImportSession {
    pub provider_id: String,
    pub source: String,
    pub id: String,
    pub project: String,
    pub modified_at: i64,
    pub title: String,
    pub messages: String,
}

#[derive(Serialize)]
pub struct LegacyDesktopExport {
    pub preferences: BTreeMap<String, String>,
    pub environments: Vec<LinkedEnvironment>,
    pub imported_sessions: Vec<ImportSession>,
}

pub struct DesktopReader(Connection);

impl DesktopReader {
    pub fn open(path: &Path, timeout: Duration) -> Result<Self> {
        let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        db.busy_timeout(timeout)?;
        Ok(Self(db))
    }

    pub fn preference(&self, key: &str) -> Result<Option<String>> {
        read_preference(&self.0, key)
    }

    pub fn has_running_run(&self) -> Result<bool> {
        running_run(&self.0)
    }

    pub fn export_legacy_store(&self) -> Result<LegacyDesktopExport> {
        let mut preferences = BTreeMap::new();
        if table_exists(&self.0, "desktop_preferences")? {
            let mut stmt = self
                .0
                .prepare("SELECT key, value FROM desktop_preferences ORDER BY key")?;
            let rows = stmt.query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?;
            for row in rows {
                let (key, value) = row?;
                preferences.insert(key, value);
            }
        }
        let environments = if table_exists(&self.0, "linked_environments")? {
            read_environments(&self.0)?
        } else {
            Vec::new()
        };
        let mut imported_sessions = Vec::new();
        if table_exists(&self.0, "agent_imported_sessions")? {
            let mut stmt = self.0.prepare(
                "SELECT provider_id, source, session_id, project, modified_at, title, messages
                 FROM agent_imported_sessions
                 ORDER BY modified_at DESC, source, session_id, provider_id",
            )?;
            let rows = stmt.query_map([], |row| {
                Ok(ImportSession {
                    provider_id: row.get(0)?,
                    source: row.get(1)?,
                    id: row.get(2)?,
                    project: row.get(3)?,
                    modified_at: row.get(4)?,
                    title: row.get(5)?,
                    messages: row.get(6)?,
                })
            })?;
            for row in rows {
                imported_sessions.push(row?);
            }
        }
        Ok(LegacyDesktopExport {
            preferences,
            environments,
            imported_sessions,
        })
    }
}

fn table_exists(db: &Connection, name: &str) -> Result<bool> {
    Ok(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name=?1)",
        [name],
        |row| row.get(0),
    )?)
}

fn read_preference(db: &Connection, key: &str) -> Result<Option<String>> {
    Ok(db
        .query_row(
            "SELECT value FROM desktop_preferences WHERE key=?",
            [key],
            |row| row.get(0),
        )
        .optional()?)
}

fn running_run(db: &Connection) -> Result<bool> {
    Ok(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM runs WHERE state='running')",
        [],
        |row| row.get(0),
    )?)
}

pub struct DesktopDatabase {
    db: Connection,
    app_dir: PathBuf,
}

impl DesktopDatabase {
    pub fn local_data_dir(&self) -> Result<PathBuf> {
        migration::consolidate_runtime(&self.db, &self.app_dir)
    }

    pub fn migrate_legacy_pairing(&self, data_dir: &Path) -> Result<()> {
        let file = self.app_dir.join("desktop.sqlite");
        if file.try_exists()? {
            crate::database::import_legacy_desktop_pairing(data_dir, &file)?;
            crate::database::archive_legacy_database(&file, &self.app_dir)?;
        }
        Ok(())
    }

    pub fn open(app_dir: &Path) -> Result<Self> {
        let db = crate::database::open(app_dir).context("无法打开 Ant³ 数据库")?;
        crate::database::import_legacy_tables(
            &db,
            &app_dir.join("desktop.sqlite"),
            &[
                "connection_config",
                "ant_numbers",
                "thread_reading_positions",
                "desktop_preferences",
                "linked_environments",
                "imported_sessions",
                "agent_imported_sessions",
            ],
            &["imported_sessions", "agent_imported_sessions"],
        )
        .context("无法迁移 Ant³ 客户端数据库")?;
        let schema = Transaction::new_unchecked(&db, TransactionBehavior::Immediate)?;
        let existing: bool = schema.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'connection_config')",
            [],
            |row| row.get(0),
        )?;
        schema.execute_batch(crate::desktop_schema())?;
        migration::migrate_imported_sessions(&schema)?;
        schema.execute(
            "INSERT OR IGNORE INTO desktop_preferences (key, value) VALUES (?1, ?2)",
            params![ONBOARDING_COMPLETE, if existing { "true" } else { "false" }],
        )?;
        schema.commit()?;
        migration::migrate_route_catalogs(&db, app_dir)?;
        Ok(Self {
            app_dir: app_dir.into(),
            db,
        })
    }

    // The main connection already ran schema setup. Workers must not rerun migrations.
    pub fn pairing_writer(app_dir: &Path) -> Result<Self> {
        let db = crate::database::connect(&crate::database::path(app_dir))?;
        db.busy_timeout(std::time::Duration::from_secs(15))?;
        Ok(Self {
            app_dir: app_dir.to_owned(),
            db,
        })
    }

    pub fn preference(&self, key: &str) -> Result<Option<String>> {
        read_preference(&self.db, key)
    }

    pub fn save_preference(&self, key: &str, value: &str) -> Result<()> {
        Self::write_preference(&self.db, key, value)
    }

    pub fn clear_preference(&self, key: &str) -> Result<()> {
        self.db
            .execute("DELETE FROM desktop_preferences WHERE key=?1", [key])?;
        Ok(())
    }

    pub fn save_preferences(&self, preferences: &[(&str, String)]) -> Result<()> {
        let tx = self.db.unchecked_transaction()?;
        for (key, value) in preferences {
            Self::write_preference(&tx, key, value)?;
        }
        tx.commit()?;
        Ok(())
    }

    fn write_preference(db: &Connection, key: &str, value: &str) -> Result<()> {
        db.execute(
            "INSERT INTO desktop_preferences (key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![key, value],
        )?;
        Ok(())
    }

    pub fn workshop_history(&self, source: &str) -> Result<Option<String>> {
        Ok(self
            .db
            .query_row(
                "SELECT snapshot FROM workshop_history WHERE source = ?1",
                [source],
                |row| row.get(0),
            )
            .optional()?)
    }

    pub fn save_workshop_history(&self, source: &str, snapshot: &str) -> Result<()> {
        self.db.execute(
            "INSERT INTO workshop_history (source, snapshot) VALUES (?1, ?2)
             ON CONFLICT(source) DO UPDATE SET snapshot = excluded.snapshot
             WHERE snapshot <> excluded.snapshot",
            params![source, snapshot],
        )?;
        Ok(())
    }

    pub fn queued_tasks(&self) -> Result<Vec<QueuedTask>> {
        let mut query = self.db.prepare(
            "SELECT id, source, created_at, title, instructions, error, execution_device FROM workshop_outbox
             ORDER BY created_at, rowid",
        )?;
        Ok(query
            .query_map([], |row| {
                Ok(QueuedTask {
                    id: row.get(0)?,
                    source: row.get(1)?,
                    created_at: row.get(2)?,
                    title: row.get(3)?,
                    instructions: row.get(4)?,
                    error: row.get(5)?,
                    execution_device: row.get(6)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?)
    }

    pub fn queue_task(&self, task: &QueuedTask, draft_key: &str) -> Result<()> {
        let tx = self.db.unchecked_transaction()?;
        tx.execute(
            "INSERT INTO workshop_outbox (id, source, created_at, title, instructions, execution_device)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![task.id, task.source, task.created_at, task.title, task.instructions, task.execution_device],
        )?;
        tx.execute("DELETE FROM desktop_preferences WHERE key=?1", [draft_key])?;
        tx.commit()?;
        Ok(())
    }

    pub fn finish_queued_task(&self, id: &str, error: Option<&str>) -> Result<()> {
        if let Some(error) = error {
            self.db.execute(
                "UPDATE workshop_outbox SET error = ?2 WHERE id = ?1",
                params![id, error],
            )?;
        } else {
            self.db
                .execute("DELETE FROM workshop_outbox WHERE id = ?1", [id])?;
        }
        Ok(())
    }

    pub fn verify_writable(&self) -> Result<()> {
        Transaction::new_unchecked(&self.db, TransactionBehavior::Immediate)?.rollback()?;
        Ok(())
    }
    pub fn connection_config(&self) -> Result<Option<ConnectionConfig>> {
        self.import_legacy(
            &self.app_dir.join("connection.json"),
            |tx, config: ConnectionConfig| {
                let mode = match config.mode {
                    Mode::Local => "local",
                    Mode::External => "external",
                };
                tx.execute(
                "INSERT INTO connection_config (id, mode, data_dir, port, codex_config_dir, model)
                 VALUES (1, ?1, ?2, ?3, ?4, ?5) ON CONFLICT(id) DO NOTHING",
                params![mode, config.data_dir.as_deref().and_then(Path::to_str), config.port,
                    config.codex_config_dir.as_deref().and_then(Path::to_str), config.model],
            )?;
                Ok(())
            },
        )?;
        Ok(self.db.query_row(
            "SELECT mode = 'local', data_dir, port, codex_config_dir, model FROM connection_config WHERE id = 1",
            [],
            |row| Ok(ConnectionConfig {
                mode: if row.get(0)? { Mode::Local } else { Mode::External },
                data_dir: row.get::<_, Option<String>>(1)?.map(PathBuf::from),
                port: row.get(2)?,
                codex_config_dir: row.get::<_, Option<String>>(3)?.map(PathBuf::from),
                model: row.get(4)?,
            }),
        ).optional()?)
    }

    pub fn ant_numbers(&self, workspace: &Path) -> Result<HashMap<String, usize>> {
        let key = workspace.as_os_str().as_encoded_bytes();
        self.import_legacy(
            &workspace.join("ant-numbers.json"),
            |tx, numbers: HashMap<String, usize>| {
                let mut insert = tx.prepare(
                    "INSERT INTO ant_numbers (workspace, instance_id, number) VALUES (?1, ?2, ?3)
                 ON CONFLICT(workspace, instance_id) DO NOTHING",
                )?;
                for (id, number) in numbers {
                    insert.execute(params![key, id, number])?;
                }
                Ok(())
            },
        )?;
        let mut query = self
            .db
            .prepare("SELECT instance_id, number FROM ant_numbers WHERE workspace = ?1")?;
        Ok(query
            .query_map([key], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?)
    }

    pub fn register_ants(
        &self,
        workspace: &Path,
        ids: Vec<String>,
    ) -> Result<Vec<(String, usize)>> {
        let key = workspace.as_os_str().as_encoded_bytes();
        let tx = Transaction::new_unchecked(&self.db, TransactionBehavior::Immediate)?;
        let mut next: usize = tx.query_row(
            "SELECT COALESCE(MAX(number), 0) + 1 FROM ant_numbers WHERE workspace = ?1",
            [key],
            |row| row.get(0),
        )?;
        let mut assigned = Vec::with_capacity(ids.len());
        for id in ids {
            let number = tx
                .query_row(
                    "SELECT number FROM ant_numbers WHERE workspace = ?1 AND instance_id = ?2",
                    params![key, id],
                    |row| row.get(0),
                )
                .optional()?;
            let number = if let Some(number) = number {
                number
            } else {
                tx.execute(
                    "INSERT INTO ant_numbers (workspace, instance_id, number) VALUES (?1, ?2, ?3)",
                    params![key, id, next],
                )?;
                let number = next;
                next += 1;
                number
            };
            assigned.push((id, number));
        }
        tx.commit()?;
        Ok(assigned)
    }

    pub fn reading_positions(&self) -> Result<ReadingPositions> {
        self.import_legacy(
            &self.app_dir.join("thread-reading-positions.json"),
            |tx, positions: ReadingPositions| {
                let mut insert = tx.prepare(
                    "INSERT INTO thread_reading_positions (root_id, row_kind, event_seq, offset)
                 VALUES (?1, ?2, ?3, ?4) ON CONFLICT(root_id) DO NOTHING",
                )?;
                for (root, (row, offset)) in positions {
                    let (kind, seq) = row_columns(row);
                    insert.execute(params![root, kind, seq, offset])?;
                }
                Ok(())
            },
        )?;
        let mut query = self
            .db
            .prepare("SELECT root_id, row_kind, event_seq, offset FROM thread_reading_positions")?;
        Ok(query
            .query_map([], |row| {
                let anchor = match row.get_ref(1)?.as_str()? {
                    "request" => TranscriptRow::Request,
                    "result" => TranscriptRow::Result,
                    _ => TranscriptRow::Activity(row.get(2)?),
                };
                Ok((row.get(0)?, (anchor, row.get(3)?)))
            })?
            .collect::<rusqlite::Result<_>>()?)
    }

    pub fn save_reading_position(
        &self,
        root: &str,
        (row, offset): (TranscriptRow, f32),
    ) -> Result<()> {
        let (kind, seq) = row_columns(row);
        self.db.execute(
            "INSERT INTO thread_reading_positions (root_id, row_kind, event_seq, offset)
             VALUES (?1, ?2, ?3, ?4) ON CONFLICT(root_id) DO UPDATE SET
             row_kind = excluded.row_kind, event_seq = excluded.event_seq, offset = excluded.offset",
            params![root, kind, seq, offset],
        )?;
        Ok(())
    }

    pub fn environments(&self) -> Result<Vec<LinkedEnvironment>> {
        read_environments(&self.db)
    }

    /// Merge device identity and routes while holding the writer reservation.
    pub fn merge_environment(
        &self,
        merge: impl FnOnce(&[LinkedEnvironment]) -> Result<LinkedEnvironment>,
    ) -> Result<LinkedEnvironment> {
        let tx = Transaction::new_unchecked(&self.db, TransactionBehavior::Immediate)?;
        let environment = merge(&read_environments(&tx)?)?;
        save_environment(&tx, &environment)?;
        tx.commit()?;
        Ok(environment)
    }

    pub fn save_environment(&self, environment: &LinkedEnvironment) -> Result<()> {
        save_environment(&self.db, environment)
    }

    pub fn remove_environment(&self, id: &str) -> Result<()> {
        let tx = self.db.unchecked_transaction()?;
        tx.execute("DELETE FROM linked_environments WHERE id=?", [id])?;
        let source = format!("linked:{id}");
        tx.execute("DELETE FROM workshop_history WHERE source=?", [&source])?;
        tx.execute("DELETE FROM workshop_outbox WHERE source=?", [&source])?;
        tx.commit()?;
        Ok(())
    }

    pub fn imported_session_keys(&self, provider: &str) -> Result<BTreeSet<(String, String)>> {
        let mut query = self.db.prepare(
            "SELECT source,session_id FROM agent_imported_sessions WHERE provider_id IN (?1,'')",
        )?;
        Ok(query
            .query_map([provider], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?)
    }

    pub fn insert_imported_session(&self, session: &ImportSession) -> Result<bool> {
        Ok(self.db.execute(
            "INSERT INTO agent_imported_sessions (source, session_id, project, modified_at, title, messages, provider_id)
             VALUES (?,?,?,?,?,?,?) ON CONFLICT(provider_id,source,session_id) DO NOTHING",
            params![session.source, session.id, session.project, session.modified_at, session.title, session.messages, session.provider_id],
        )? > 0)
    }

    pub fn imported_sessions(&self, provider: &str, source: &str) -> Result<Vec<ImportedSession>> {
        let mut query = self.db.prepare(
            "SELECT source,session_id,project,title FROM agent_imported_sessions AS session
             WHERE source=?1 AND provider_id IN (?2,'')
               AND (provider_id=?2 OR NOT EXISTS(
                   SELECT 1 FROM agent_imported_sessions AS specific
                   WHERE specific.source=session.source AND specific.session_id=session.session_id
                     AND specific.provider_id=?2))
             ORDER BY modified_at DESC",
        )?;
        Ok(query
            .query_map(params![source, provider], |row| {
                Ok(ImportedSession {
                    source: row.get(0)?,
                    id: row.get(1)?,
                    project: row.get(2)?,
                    title: row.get(3)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?)
    }

    pub fn imported_session_messages(
        &self,
        provider: &str,
        source: &str,
        id: &str,
    ) -> Result<Option<String>> {
        Ok(self
            .db
            .query_row(
                "SELECT messages FROM agent_imported_sessions WHERE source=?1 AND session_id=?2
             AND provider_id IN (?3,'') ORDER BY provider_id=?3 DESC LIMIT 1",
                params![source, id, provider],
                |row| row.get(0),
            )
            .optional()?)
    }

    pub fn has_running_run(&self) -> Result<bool> {
        running_run(&self.db)
    }

    pub fn telemetry_settings(&self, id: i64) -> Result<Option<super::types::TelemetrySettings>> {
        Ok(super::telemetry::read_settings(&self.db, id)?)
    }

    pub fn save_telemetry_settings(
        &self,
        id: i64,
        enabled: bool,
        endpoints: &str,
        ca_pem: &str,
        ingest_key: &str,
        enabled_at: i64,
    ) -> Result<()> {
        let tx = Transaction::new_unchecked(&self.db, TransactionBehavior::Immediate)?;
        super::telemetry::write_settings(
            &tx, id, enabled, endpoints, ca_pem, ingest_key, enabled_at,
        )?;
        tx.commit()?;
        Ok(())
    }

    fn import_legacy<T: DeserializeOwned>(
        &self,
        path: &Path,
        import: impl FnOnce(&Transaction<'_>, T) -> Result<()>,
    ) -> Result<()> {
        let bytes = match fs::read(path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
            Err(error) => {
                return Err(error).with_context(|| format!("无法读取 {}", path.display()));
            }
        };
        let legacy = serde_json::from_slice(&bytes)
            .with_context(|| format!("{} 格式无效", path.display()))?;
        let tx = Transaction::new_unchecked(&self.db, TransactionBehavior::Immediate)?;
        import(&tx, legacy).with_context(|| format!("无法迁移 {}", path.display()))?;
        tx.commit()?;
        if fs::read(path).is_ok_and(|current| current == bytes)
            && let Err(error) = fs::remove_file(path)
            && error.kind() != ErrorKind::NotFound
        {
            eprintln!("无法清理已迁移的 {}：{error}", path.display());
        }
        Ok(())
    }
}

fn row_columns(row: TranscriptRow) -> (&'static str, Option<i64>) {
    match row {
        TranscriptRow::Archived(_) => ("request", None),
        TranscriptRow::Request => ("request", None),
        TranscriptRow::Activity(seq) => ("activity", Some(seq)),
        TranscriptRow::Result => ("result", None),
    }
}

fn read_environments(db: &Connection) -> Result<Vec<LinkedEnvironment>> {
    let mut query = db.prepare(
        "SELECT id,name,endpoint,token,enabled,routes,host_id FROM linked_environments ORDER BY name,endpoint",
    )?;
    let environments = query.query_map([], |row| {
        Ok(LinkedEnvironment {
            id: row.get(0)?,
            name: row.get(1)?,
            endpoint: row.get(2)?,
            token: row.get(3)?,
            enabled: row.get(4)?,
            routes: serde_json::from_str(&row.get::<_, String>(5)?).map_err(|error| {
                rusqlite::Error::FromSqlConversionFailure(
                    5,
                    rusqlite::types::Type::Text,
                    Box::new(error),
                )
            })?,
            host_id: row.get(6)?,
        })
    })?;
    Ok(environments.collect::<rusqlite::Result<_>>()?)
}

fn save_environment(db: &Connection, environment: &LinkedEnvironment) -> Result<()> {
    db.execute(
        "INSERT INTO linked_environments (id,name,endpoint,token,permissions,enabled,routes,host_id)
         VALUES (?,?,?,?,3,?,?,?)
         ON CONFLICT(id) DO UPDATE SET name=excluded.name,endpoint=excluded.endpoint,
         token=excluded.token, permissions=excluded.permissions, enabled=excluded.enabled,
         routes=excluded.routes, host_id=excluded.host_id",
        params![environment.id, environment.name, environment.endpoint, environment.token,
            environment.enabled, serde_json::to_string(&environment.routes)?, environment.host_id],
    )?;
    Ok(())
}
