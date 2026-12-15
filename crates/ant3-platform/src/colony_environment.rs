use crate::{domain::*, store::Store};
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::{path::Path, time::{SystemTime, UNIX_EPOCH}};
use uuid::Uuid;

use crate::limits::COLONY_DIRECTORY_ROOTS as MAX_ROOTS;
use crate::limits::COLONY_INDEX_PAGE as PAGE_SIZE;

const MEMORY_BYTES: usize = 8 * 1024;
const TOTAL_MEMORY_BYTES: usize = 32 * 1024;
const MEMORY_DOCUMENT_LIMIT: usize = 32;
const LEGACY_MEMORY_ID: &str = "legacy";

#[derive(Debug, Serialize, Deserialize)]
pub struct MemoryDocument {
    pub id: String,
    pub name: String,
    pub text: String,
    pub revision: i64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MemoryUpdate {
    pub name: String,
    pub text: String,
    pub revision: Option<i64>,
}

fn manual_documents(connection: &rusqlite::Connection) -> PResult<Vec<MemoryDocument>> {
    let mut statement = connection.prepare(
        "SELECT id,name,text,revision FROM colony_memory_documents ORDER BY name COLLATE NOCASE,id",
    )?;
    let rows = statement.query_map([], |row| {
        Ok(MemoryDocument {
            id: row.get(0)?,
            name: row.get(1)?,
            text: row.get(2)?,
            revision: row.get(3)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

fn memory_documents(connection: &rusqlite::Connection) -> PResult<Vec<MemoryDocument>> {
    let mut docs = manual_documents(connection)?;
    let mut stmt = connection.prepare(
        "SELECT id,name,text,revision FROM learned_memory WHERE text IS NOT NULL
         AND (expires_at IS NULL OR expires_at>?) ORDER BY corrected DESC,observed_at DESC,id",
    )?;
    for row in stmt.query_map([now()], |r| Ok(MemoryDocument {
        id: r.get(0)?, name: r.get(1)?, text: r.get(2)?, revision: r.get(3)?,
    }))? {
        docs.push(row?);
    }
    Ok(docs)
}

fn write_memory(
    tx: &rusqlite::Transaction<'_>,
    id: &str,
    input: MemoryUpdate,
    legacy: bool,
) -> PResult<Vec<MemoryDocument>> {
    let name = input.name.trim();
    if name.is_empty() || name.len() > 160 || name.chars().any(char::is_control) {
        return Err(fault(400, "invalid_colony_memory_name"));
    }
    if input.text.len() > MEMORY_BYTES {
        return Err(fault(400, "colony_memory_too_large"));
    }
    if id.starts_with("learned-") {
        if input.text.trim().is_empty() || tx.execute(
            "UPDATE learned_memory SET name=?,text=?,corrected=1,revision=revision+1,expires_at=NULL
             WHERE id=? AND revision=? AND text IS NOT NULL",
            params![name,input.text,id,input.revision],
        )? != 1 {
            return Err(fault(409, "colony_memory_changed"));
        }
        return memory_documents(tx);
    }
    let documents = manual_documents(tx)?;
    let existing = documents.iter().find(|document| document.id == id);
    if existing.is_some_and(|document| document.name == name && document.text == input.text) {
        return memory_documents(tx);
    }
    if !legacy && existing.map(|document| document.revision) != input.revision {
        return Err(fault(409, "colony_memory_changed"));
    }
    if documents
        .iter()
        .any(|document| document.id != id && document.name.eq_ignore_ascii_case(name))
    {
        return Err(fault(409, "colony_memory_name_taken"));
    }
    let remaining = documents.iter().filter(|document| document.id != id);
    if remaining.clone().count() >= MEMORY_DOCUMENT_LIMIT
        || remaining
            .map(|document| document.name.len() + document.text.len())
            .sum::<usize>()
            + name.len()
            + input.text.len()
            > TOTAL_MEMORY_BYTES
    {
        return Err(fault(400, "colony_memory_limit"));
    }
    tx.execute(
        "INSERT INTO colony_memory_documents(id,name,text) VALUES(?,?,?)
         ON CONFLICT(id) DO UPDATE SET name=excluded.name,text=excluded.text,revision=revision+1",
        params![id, name, input.text],
    )?;
    memory_documents(tx)
}

impl Store {
    pub fn owner_instructions(&self) -> PResult<Vec<MemoryDocument>> {
        manual_documents(&*self.lock()?)
    }

    pub fn colony_memory_documents(&self) -> PResult<Vec<MemoryDocument>> {
        let connection = self.lock()?;
        memory_documents(&connection)
    }

    pub fn update_colony_memory(
        &self,
        id: &str,
        input: MemoryUpdate,
    ) -> PResult<Vec<MemoryDocument>> {
        if id != LEGACY_MEMORY_ID && !id.starts_with("learned-") && Uuid::parse_str(id).is_err() {
            return Err(fault(400, "invalid_colony_memory_id"));
        }
        self.transaction(|tx| write_memory(tx, id, input, false))
    }

    pub fn remove_colony_memory(&self, id: &str, revision: i64) -> PResult<Vec<MemoryDocument>> {
        self.transaction(|tx| {
            if id.starts_with("learned-") {
                let changed = tx.execute(
                    "UPDATE learned_memory SET kind=NULL,scope=NULL,name=NULL,text=NULL,source_run=NULL,
                     evidence=NULL,observed_at=NULL,expires_at=NULL,corrected=0,confirmations=0,revision=revision+1
                     WHERE id=? AND revision=? AND text IS NOT NULL",params![id,revision])?;
                if changed == 0 && tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM learned_memory WHERE id=? AND text IS NOT NULL)",
                    [id], |r| r.get::<_,bool>(0))? {
                    return Err(fault(409,"colony_memory_changed"));
                }
                return memory_documents(tx);
            }
            let current: Option<i64> = tx
                .query_row(
                    "SELECT revision FROM colony_memory_documents WHERE id=?",
                    [id],
                    |row| row.get(0),
                )
                .optional()?;
            if current.is_some_and(|current| current != revision) {
                return Err(fault(409, "colony_memory_changed"));
            }
            tx.execute("DELETE FROM colony_memory_documents WHERE id=?", [id])?;
            memory_documents(tx)
        })
    }

    pub fn colony_memory(&self) -> PResult<String> {
        Ok(self
            .lock()?
            .query_row(
                "SELECT text FROM colony_memory_documents WHERE id=?",
                [LEGACY_MEMORY_ID],
                |row| row.get(0),
            )
            .optional()?
            .unwrap_or_default())
    }

    pub fn save_colony_memory(&self, text: &str) -> PResult<()> {
        self.transaction(|tx| {
            let documents = memory_documents(tx)?;
            let name = documents
                .iter()
                .find(|document| document.id == LEGACY_MEMORY_ID)
                .map(|document| document.name.clone())
                .unwrap_or_else(|| {
                    std::iter::once("记忆".to_owned())
                        .chain((2..).map(|index| format!("记忆 {index}")))
                        .find(|name| !documents.iter().any(|document| document.name == *name))
                        .unwrap()
                });
            write_memory(
                tx,
                LEGACY_MEMORY_ID,
                MemoryUpdate {
                    name,
                    text: text.into(),
                    revision: None,
                },
                true,
            )?;
            Ok(())
        })
    }
}

#[derive(Debug, Serialize)]
pub struct Folder {
    pub id: String,
    pub path: String,
    pub state: String,
    pub indexed_at: Option<i64>,
    pub entry_count: usize,
    pub error: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct Entry {
    pub path: String,
    pub kind: &'static str,
    pub modified_at: Option<i64>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Search {
    #[serde(default)]
    pub query: String,
    pub folder_id: Option<String>,
    #[serde(default)]
    pub extensions: Vec<String>,
    pub modified_since: Option<i64>,
    pub modified_before: Option<i64>,
    pub kind: Option<String>,
    #[serde(default)]
    pub count_only: bool,
    #[serde(default)]
    pub offset: usize,
}

pub struct ScanJob {
    id: String,
    pub root: String,
    generation: i64,
}

pub struct Scan {
    pub entries: Vec<Entry>,
    pub incomplete: bool,
}

pub fn timestamp(time: SystemTime) -> Option<i64> {
    let seconds = match time.duration_since(UNIX_EPOCH) {
        Ok(duration) => i64::try_from(duration.as_secs()).ok()?,
        Err(error) => -i64::try_from(error.duration().as_secs()).ok()?,
    };
    Some(seconds)
}

impl Store {
    pub fn colony_folders(&self) -> PResult<Vec<Folder>> {
        let connection = self.lock()?;
        let mut statement = connection.prepare(
            "SELECT id, path, state, indexed_at, entry_count, error
             FROM colony_environment_folders ORDER BY path",
        )?;
        let rows = statement.query_map([], |row| {
            Ok(Folder {
                id: row.get(0)?,
                path: row.get(1)?,
                state: row.get(2)?,
                indexed_at: row.get(3)?,
                entry_count: row.get(4)?,
                error: row.get(5)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn register_colony_folders(&self, paths: Vec<String>) -> PResult<Vec<Folder>> {
        if paths.is_empty() || paths.len() > MAX_ROOTS {
            return Err(fault(400, "invalid_colony_folder_count"));
        }
        {
            let mut connection = self.lock()?;
            let transaction = connection.transaction()?;
            for path in paths {
                transaction.execute(
                    "INSERT OR IGNORE INTO colony_environment_folders (id, path) VALUES (?1, ?2)",
                    params![Uuid::new_v4().to_string(), path],
                )?;
            }
            let count: usize = transaction.query_row(
                "SELECT count(*) FROM colony_environment_folders",
                [],
                |row| row.get(0),
            )?;
            if count > MAX_ROOTS {
                return Err(fault(400, "colony_folder_limit"));
            }
            transaction.commit()?;
        }
        self.colony_folders()
    }

    pub fn queue_colony_scan(&self, id: &str) -> PResult<Vec<Folder>> {
        let updated = self.lock()?.execute(
            "UPDATE colony_environment_folders
             SET generation = generation + 1, state = 'queued', error = NULL WHERE id = ?1",
            [id],
        )?;
        if updated == 0 {
            return Err(fault(404, "colony_folder_not_found"));
        }
        self.colony_folders()
    }

    pub fn remove_colony_folder(&self, id: &str) -> PResult<Vec<Folder>> {
        self.lock()?
            .execute("DELETE FROM colony_environment_folders WHERE id = ?1", [id])?;
        self.colony_folders()
    }

    pub fn colony_environment_search(&self, search: &Search) -> PResult<serde_json::Value> {
        if search.extensions.len() > 64
            || search.extensions.iter().any(|ext| ext.is_empty() || ext.len()>32 || ext.contains('/'))
            || search.kind.as_deref().is_some_and(|kind| !matches!(kind, "directory" | "file"))
            || search.query.len() > crate::limits::COLONY_SEARCH_QUERY_BYTES
            || search.offset > i64::MAX as usize - PAGE_SIZE
        {
            return Err(fault(400, "invalid_colony_search"));
        }
        let connection = self.lock()?;
        let extensions: Vec<_> = search.extensions.iter().map(|s| s.trim_start_matches('.').to_ascii_lowercase()).collect();
        if extensions.iter().any(String::is_empty) { return Err(fault(400, "invalid_colony_search")); }
        let filter = "FROM colony_environment_entries e JOIN colony_environment_folders f ON f.id = e.folder_id
             WHERE (?1 IS NULL OR e.folder_id = ?1)
               AND (instr(lower(e.path), lower(?2)) > 0 OR instr(lower(f.path), lower(?2)) > 0)
               AND (?3 IS NULL OR e.kind=?3)
               AND (?4 IS NULL OR e.modified_at>=?4) AND (?5 IS NULL OR e.modified_at<?5)
               AND (?6='[]' OR (e.kind='file' AND EXISTS
                    (SELECT 1 FROM json_each(?6) WHERE lower(substr(e.path,-length(value)-1))='.'||value)))";
        let extensions = serde_json::to_string(&extensions)?;
        let filters = params![search.folder_id, search.query.trim(), search.kind, search.modified_since, search.modified_before, extensions];
        if search.count_only {
            let count: i64 = connection.query_row(&format!("SELECT count(*) {filter}"), filters, |r| r.get(0))?;
            let incomplete: i64 = connection.query_row(
                "SELECT count(*) FROM colony_environment_folders WHERE (?1 IS NULL OR id=?1) AND state!='ready'",
                [&search.folder_id], |r| r.get(0))?;
            return Ok(serde_json::json!({"indexed_matches":count,"incomplete_folders":incomplete}));
        }
        let mut statement = connection.prepare(&format!(
            "SELECT e.folder_id, f.path, e.path, e.kind, e.modified_at {filter}
             ORDER BY e.folder_id, e.path LIMIT ?7 OFFSET ?8"))?;
        let rows = statement.query_map(
            params![search.folder_id, search.query.trim(), search.kind, search.modified_since, search.modified_before, extensions, PAGE_SIZE + 1, search.offset],
            |row| Ok(serde_json::json!({
                "folder_id": row.get::<_, String>(0)?,
                "folder": row.get::<_, String>(1)?,
                "path": row.get::<_, String>(2)?,
                "name": Path::new(&row.get::<_, String>(2)?).file_name().and_then(|name| name.to_str()),
                "kind": row.get::<_, String>(3)?,
                "modified_at": row.get::<_, Option<i64>>(4)?,
            })),
        )?;
        let mut entries: Vec<_> = rows.collect::<rusqlite::Result<_>>()?;
        let next_offset = (entries.len() > PAGE_SIZE).then_some(search.offset + PAGE_SIZE);
        entries.truncate(PAGE_SIZE);
        Ok(serde_json::json!({"entries": entries, "next_offset": next_offset}))
    }

    pub fn search_colony_environment_for_run(
        &self,
        run: &str,
        search: &Search,
    ) -> PResult<serde_json::Value> {
        self.board_transaction(|transaction| {
            crate::board::active_scope(transaction, run)?;
            Ok(())
        })?;
        self.colony_environment_search(search)
    }

    pub fn recover_colony_scans(&self) -> PResult<()> {
        self.lock()?.execute(
            "UPDATE colony_environment_folders SET state = 'queued' WHERE state = 'scanning'",
            [],
        )?;
        Ok(())
    }

    pub fn take_colony_scan(&self) -> PResult<Option<ScanJob>> {
        let row = self.lock()?.query_row(
            "UPDATE colony_environment_folders SET state = 'scanning'
             WHERE id = (SELECT id FROM colony_environment_folders WHERE state = 'queued' ORDER BY rowid LIMIT 1)
             RETURNING id, path, generation",
            [],
            |row| Ok(ScanJob { id: row.get(0)?, root: row.get(1)?, generation: row.get(2)? }),
        ).optional()?;
        Ok(row)
    }

    pub fn finish_colony_scan(&self, job: ScanJob, result: Result<Scan, &'static str>) -> PResult<()> {
        let mut connection = self.lock()?;
        let transaction = connection.transaction()?;
        let (state, error) = match &result {
            Ok(scan) if scan.incomplete => ("partial", Some("colony_scan_incomplete")),
            Ok(_) => ("ready", None),
            Err(error) => ("failed", Some(*error)),
        };
        let matches = transaction.execute(
            "UPDATE colony_environment_folders SET state = ?3, error = ?4
             WHERE id = ?1 AND generation = ?2 AND state = 'scanning'",
            params![job.id, job.generation, state, error],
        )?;
        if matches == 0 {
            return Ok(());
        }
        if let Ok(scan) = result {
            transaction.execute(
                "DELETE FROM colony_environment_entries WHERE folder_id = ?1",
                [&job.id],
            )?;
            {
                let mut insert = transaction.prepare(
                    "INSERT INTO colony_environment_entries (folder_id, path, kind, modified_at)
                     VALUES (?1, ?2, ?3, ?4)",
                )?;
                for entry in &scan.entries {
                    insert.execute(params![job.id, entry.path, entry.kind, entry.modified_at])?;
                }
            }
            transaction.execute(
                "UPDATE colony_environment_folders SET indexed_at = ?2, entry_count = ?3 WHERE id = ?1",
                params![job.id, timestamp(SystemTime::now()), scan.entries.len()],
            )?;
        }
        transaction.commit()?;
        Ok(())
    }
}

pub fn skip_directory(path: &Path) -> bool {
    matches!(
        path.file_name().and_then(|name| name.to_str()),
        Some(
            "node_modules"
                | "bower_components"
                | ".pnpm-store"
                | "vendor"
                | "target"
                | ".git"
                | ".hg"
                | ".svn"
                | ".venv"
                | "__pycache__"
                | ".gradle"
                | ".build"
                | "DerivedData"
                | "Pods"
                | ".next"
                | ".nuxt"
                | ".dart_tool"
        )
    ) || [
        ".cargo/registry",
        ".cargo/git",
        ".yarn/cache",
        ".yarn/unplugged",
        "go/pkg/mod",
    ]
    .iter()
    .any(|suffix| path.ends_with(suffix))
}

pub(crate) fn migrate_colony_index_exclusions(tx: &rusqlite::Transaction<'_>) -> PResult<()> {
    let mut folders =
        tx.prepare("SELECT id, path FROM colony_environment_folders WHERE indexed_at IS NOT NULL")?;
    let roots = folders.query_map([], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
    })?;
    let mut select = tx.prepare(
        "SELECT path, kind = 'directory' FROM colony_environment_entries WHERE folder_id=?1",
    )?;
    let mut delete =
        tx.prepare("DELETE FROM colony_environment_entries WHERE folder_id=?1 AND path=?2")?;
    for root in roots {
        let (folder_id, root) = root?;
        let root = Path::new(&root);
        let rows = select.query_map([&folder_id], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, bool>(1)?))
        })?;
        let mut excluded = Vec::new();
        for row in rows {
            let (relative, is_directory) = row?;
            let path = root.join(&relative);
            let directory = if is_directory {
                Some(path.as_path())
            } else {
                path.parent()
            };
            if directory
                .into_iter()
                .flat_map(Path::ancestors)
                .take_while(|path| *path != root)
                .any(skip_directory)
            {
                excluded.push(relative);
            }
        }
        for path in excluded {
            delete.execute(params![folder_id, path])?;
        }
    }
    // Rescan with the freed entry budget, retaining valid cached paths if a root is offline.
    tx.execute(
        "UPDATE colony_environment_folders AS f
         SET entry_count = (SELECT count(*) FROM colony_environment_entries WHERE folder_id=f.id),
             generation = generation + 1, state = 'queued', error = NULL
         WHERE indexed_at IS NOT NULL",
        [],
    )?;
    Ok(())
}
