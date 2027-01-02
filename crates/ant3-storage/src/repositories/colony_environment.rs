//! Storage-owned persistence for the colony environment index and memory.
use crate::PResult;
use rusqlite::{OptionalExtension, Transaction, params};
use serde_json::{Value, json};
use std::path::Path;

#[derive(Debug)]
pub struct MemoryDocumentRecord {
    pub id: String,
    pub name: String,
    pub text: String,
    pub revision: i64,
}

pub fn manual_memory_documents(tx: &Transaction<'_>) -> PResult<Vec<MemoryDocumentRecord>> {
    let mut statement = tx.prepare(
        "SELECT id,name,text,revision FROM colony_memory_documents ORDER BY name COLLATE NOCASE,id",
    )?;
    Ok(statement
        .query_map([], |row| {
            Ok(MemoryDocumentRecord {
                id: row.get(0)?,
                name: row.get(1)?,
                text: row.get(2)?,
                revision: row.get(3)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?)
}

pub fn memory_documents(tx: &Transaction<'_>, now: i64) -> PResult<Vec<MemoryDocumentRecord>> {
    let mut docs = manual_memory_documents(tx)?;
    let mut statement = tx.prepare(
        "SELECT id,name,text,revision FROM learned_memory WHERE text IS NOT NULL
         AND (expires_at IS NULL OR expires_at>?) ORDER BY corrected DESC,observed_at DESC,id",
    )?;
    for row in statement.query_map([now], |row| {
        Ok(MemoryDocumentRecord {
            id: row.get(0)?,
            name: row.get(1)?,
            text: row.get(2)?,
            revision: row.get(3)?,
        })
    })? {
        docs.push(row?);
    }
    Ok(docs)
}

impl crate::Database {
    #[allow(clippy::too_many_arguments)]
    pub fn write_memory_document(
        &self,
        id: &str,
        name: &str,
        text: &str,
        revision: Option<i64>,
        legacy: bool,
        max_documents: usize,
        total_bytes: usize,
        at: i64,
    ) -> PResult<Vec<MemoryDocumentRecord>> {
        self.immediate_transaction(|tx| {
            if id.starts_with("learned-") {
                if update_learned_memory(tx, id, name, text, revision)? != 1 {
                    return Err(crate::fault(409, "colony_memory_changed"));
                }
                return memory_documents(tx, at);
            }
            let documents = manual_memory_documents(tx)?;
            let existing = documents.iter().find(|document| document.id == id);
            if existing.is_some_and(|document| document.name == name && document.text == text) {
                return memory_documents(tx, at);
            }
            if !legacy && existing.map(|document| document.revision) != revision {
                return Err(crate::fault(409, "colony_memory_changed"));
            }
            if documents.iter().any(|document| {
                document.id != id
                    && document.id.starts_with("colony-") == id.starts_with("colony-")
                    && document.name.eq_ignore_ascii_case(name)
            }) {
                return Err(crate::fault(409, "colony_memory_name_taken"));
            }
            let remaining = documents.iter().filter(|document| document.id != id);
            if remaining.clone().count() >= max_documents
                || remaining
                    .map(|document| document.name.len() + document.text.len())
                    .sum::<usize>()
                    + name.len()
                    + text.len()
                    > total_bytes
            {
                return Err(crate::fault(400, "colony_memory_limit"));
            }
            insert_memory_document(tx, id, name, text)?;
            memory_documents(tx, at)
        })
    }

    pub fn remove_memory_document(
        &self,
        id: &str,
        revision: i64,
        at: i64,
    ) -> PResult<Vec<MemoryDocumentRecord>> {
        self.immediate_transaction(|tx| {
            if id.starts_with("learned-") {
                let changed = clear_learned_memory(tx, id, revision)?;
                if changed == 0 && learned_memory_exists(tx, id)? {
                    return Err(crate::fault(409, "colony_memory_changed"));
                }
                return memory_documents(tx, at);
            }
            let current = memory_revision(tx, id)?;
            if current.is_some_and(|current| current != revision) {
                return Err(crate::fault(409, "colony_memory_changed"));
            }
            delete_memory_document(tx, id)?;
            memory_documents(tx, at)
        })
    }

    pub fn manual_memory_documents(&self) -> PResult<Vec<MemoryDocumentRecord>> {
        self.transaction(manual_memory_documents)
    }

    pub fn memory_documents(&self, at: i64) -> PResult<Vec<MemoryDocumentRecord>> {
        self.transaction(|tx| memory_documents(tx, at))
    }

    pub fn legacy_memory(&self, id: &str) -> PResult<Option<String>> {
        self.transaction(|tx| legacy_memory(tx, id))
    }
}

pub fn update_learned_memory(
    tx: &Transaction<'_>,
    id: &str,
    name: &str,
    text: &str,
    revision: Option<i64>,
) -> PResult<usize> {
    Ok(tx.execute(
        "UPDATE learned_memory SET name=?,text=?,corrected=1,revision=revision+1,expires_at=NULL
         WHERE id=? AND revision=? AND text IS NOT NULL",
        params![name, text, id, revision],
    )?)
}

pub fn insert_memory_document(
    tx: &Transaction<'_>,
    id: &str,
    name: &str,
    text: &str,
) -> PResult<()> {
    tx.execute(
        "INSERT INTO colony_memory_documents(id,name,text) VALUES(?,?,?)
         ON CONFLICT(id) DO UPDATE SET name=excluded.name,text=excluded.text,revision=revision+1",
        params![id, name, text],
    )?;
    Ok(())
}

pub fn clear_learned_memory(tx: &Transaction<'_>, id: &str, revision: i64) -> PResult<usize> {
    Ok(tx.execute(
        "UPDATE learned_memory SET kind=NULL,scope=NULL,name=NULL,text=NULL,source_run=NULL,
         evidence=NULL,observed_at=NULL,expires_at=NULL,corrected=0,confirmations=0,revision=revision+1
         WHERE id=? AND revision=? AND text IS NOT NULL",
        params![id, revision],
    )?)
}

pub fn learned_memory_exists(tx: &Transaction<'_>, id: &str) -> PResult<bool> {
    Ok(tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM learned_memory WHERE id=? AND text IS NOT NULL)",
        [id],
        |row| row.get(0),
    )?)
}

pub fn memory_revision(tx: &Transaction<'_>, id: &str) -> PResult<Option<i64>> {
    Ok(tx
        .query_row(
            "SELECT revision FROM colony_memory_documents WHERE id=?",
            [id],
            |row| row.get(0),
        )
        .optional()?)
}

pub fn delete_memory_document(tx: &Transaction<'_>, id: &str) -> PResult<()> {
    tx.execute("DELETE FROM colony_memory_documents WHERE id=?", [id])?;
    Ok(())
}

pub fn legacy_memory(tx: &Transaction<'_>, id: &str) -> PResult<Option<String>> {
    Ok(tx
        .query_row(
            "SELECT text FROM colony_memory_documents WHERE id=?",
            [id],
            |row| row.get(0),
        )
        .optional()?)
}

#[derive(Debug)]
pub struct FolderRecord {
    pub id: String,
    pub path: String,
    pub state: String,
    pub indexed_at: Option<i64>,
    pub entry_count: usize,
    pub error: Option<String>,
}

pub fn folders(tx: &Transaction<'_>) -> PResult<Vec<FolderRecord>> {
    let mut statement = tx.prepare(
        "SELECT id,path,state,indexed_at,entry_count,error
         FROM colony_environment_folders ORDER BY path",
    )?;
    Ok(statement
        .query_map([], |row| {
            Ok(FolderRecord {
                id: row.get(0)?,
                path: row.get(1)?,
                state: row.get(2)?,
                indexed_at: row.get(3)?,
                entry_count: row.get(4)?,
                error: row.get(5)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?)
}

impl crate::Database {
    pub fn colony_folders(&self) -> PResult<Vec<FolderRecord>> {
        self.transaction(folders)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn colony_search(
        &self,
        folder_id: Option<&str>,
        query: &str,
        kind: Option<&str>,
        modified_since: Option<i64>,
        modified_before: Option<i64>,
        extensions: &str,
        count_only: bool,
        page_size: usize,
        offset: usize,
    ) -> PResult<Value> {
        self.transaction(|tx| {
            search(
                tx,
                folder_id,
                query,
                kind,
                modified_since,
                modified_before,
                extensions,
                count_only,
                page_size,
                offset,
            )
        })
    }

    pub fn register_colony_folders(&self, paths: &[String]) -> PResult<usize> {
        self.immediate_transaction(|tx| register_folders(tx, paths))
    }

    pub fn queue_colony_folder(&self, id: &str) -> PResult<usize> {
        self.immediate_transaction(|tx| queue_folder(tx, id))
    }

    pub fn delete_colony_folder(&self, id: &str) -> PResult<()> {
        self.immediate_transaction(|tx| delete_folder(tx, id))
    }

    pub fn recover_colony_scans(&self) -> PResult<()> {
        self.immediate_transaction(recover_scans)
    }

    pub fn take_colony_scan(&self) -> PResult<Option<ScanJobRecord>> {
        self.immediate_transaction(take_scan)
    }

    pub fn finish_colony_scan(
        &self,
        job: &ScanJobRecord,
        state: &str,
        error: Option<&str>,
        indexed_at: Option<i64>,
        entries: &[(String, &'static str, Option<i64>)],
    ) -> PResult<bool> {
        self.immediate_transaction(|tx| finish_scan(tx, job, state, error, indexed_at, entries))
    }
}

pub fn register_folders(tx: &Transaction<'_>, paths: &[String]) -> PResult<usize> {
    for path in paths {
        tx.execute(
            "INSERT OR IGNORE INTO colony_environment_folders (id,path) VALUES (?1,?2)",
            params![uuid::Uuid::new_v4().to_string(), path],
        )?;
    }
    Ok(tx.query_row(
        "SELECT count(*) FROM colony_environment_folders",
        [],
        |row| row.get(0),
    )?)
}

pub fn queue_folder(tx: &Transaction<'_>, id: &str) -> PResult<usize> {
    Ok(tx.execute(
        "UPDATE colony_environment_folders
         SET generation=generation+1,state='queued',error=NULL WHERE id=?1",
        [id],
    )?)
}

pub fn delete_folder(tx: &Transaction<'_>, id: &str) -> PResult<()> {
    tx.execute("DELETE FROM colony_environment_folders WHERE id=?1", [id])?;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub fn search(
    tx: &Transaction<'_>,
    folder_id: Option<&str>,
    query: &str,
    kind: Option<&str>,
    modified_since: Option<i64>,
    modified_before: Option<i64>,
    extensions: &str,
    count_only: bool,
    page_size: usize,
    offset: usize,
) -> PResult<Value> {
    let filter = "FROM colony_environment_entries e JOIN colony_environment_folders f ON f.id=e.folder_id
         WHERE (?1 IS NULL OR e.folder_id=?1)
           AND (instr(lower(e.path),lower(?2))>0 OR instr(lower(f.path),lower(?2))>0)
           AND (?3 IS NULL OR e.kind=?3)
           AND (?4 IS NULL OR e.modified_at>=?4) AND (?5 IS NULL OR e.modified_at<?5)
           AND (?6='[]' OR (e.kind='file' AND EXISTS
                (SELECT 1 FROM json_each(?6) WHERE lower(substr(e.path,-length(value)-1))='.'||value)))";
    let filters = params![
        folder_id,
        query,
        kind,
        modified_since,
        modified_before,
        extensions
    ];
    if count_only {
        let count: i64 = tx.query_row(&format!("SELECT count(*) {filter}"), filters, |row| {
            row.get(0)
        })?;
        let incomplete: i64 = tx.query_row(
            "SELECT count(*) FROM colony_environment_folders WHERE (?1 IS NULL OR id=?1) AND state!='ready'",
            [folder_id],
            |row| row.get(0),
        )?;
        return Ok(json!({"indexed_matches":count,"incomplete_folders":incomplete}));
    }
    let mut statement = tx.prepare(&format!(
        "SELECT e.folder_id,f.path,e.path,e.kind,e.modified_at {filter}
         ORDER BY e.folder_id,e.path LIMIT ?7 OFFSET ?8"
    ))?;
    let rows = statement.query_map(
        params![
            folder_id,
            query,
            kind,
            modified_since,
            modified_before,
            extensions,
            page_size + 1,
            offset
        ],
        |row| {
            let path: String = row.get(2)?;
            Ok(json!({
                "folder_id": row.get::<_, String>(0)?,
                "folder": row.get::<_, String>(1)?,
                "path": path,
                "name": Path::new(&path).file_name().and_then(|name| name.to_str()),
                "kind": row.get::<_, String>(3)?,
                "modified_at": row.get::<_, Option<i64>>(4)?,
            }))
        },
    )?;
    let mut entries: Vec<_> = rows.collect::<rusqlite::Result<_>>()?;
    let next_offset = (entries.len() > page_size).then_some(offset + page_size);
    entries.truncate(page_size);
    Ok(json!({"entries":entries,"next_offset":next_offset}))
}

pub fn recover_scans(tx: &Transaction<'_>) -> PResult<()> {
    tx.execute(
        "UPDATE colony_environment_folders SET state='queued' WHERE state='scanning'",
        [],
    )?;
    Ok(())
}

#[derive(Debug)]
pub struct ScanJobRecord {
    pub id: String,
    pub root: String,
    pub generation: i64,
}

pub fn take_scan(tx: &Transaction<'_>) -> PResult<Option<ScanJobRecord>> {
    Ok(tx
        .query_row(
            "UPDATE colony_environment_folders SET state='scanning'
             WHERE id=(SELECT id FROM colony_environment_folders WHERE state='queued' ORDER BY rowid LIMIT 1)
             RETURNING id,path,generation",
            [],
            |row| Ok(ScanJobRecord { id: row.get(0)?, root: row.get(1)?, generation: row.get(2)? }),
        )
        .optional()?)
}

pub fn finish_scan(
    tx: &Transaction<'_>,
    job: &ScanJobRecord,
    state: &str,
    error: Option<&str>,
    indexed_at: Option<i64>,
    entries: &[(String, &'static str, Option<i64>)],
) -> PResult<bool> {
    let matched = tx.execute(
        "UPDATE colony_environment_folders SET state=?3,error=?4
         WHERE id=?1 AND generation=?2 AND state='scanning'",
        params![job.id, job.generation, state, error],
    )?;
    if matched == 0 {
        return Ok(false);
    }
    if indexed_at.is_some() {
        tx.execute(
            "DELETE FROM colony_environment_entries WHERE folder_id=?1",
            [&job.id],
        )?;
        let mut insert = tx.prepare(
            "INSERT INTO colony_environment_entries(folder_id,path,kind,modified_at) VALUES(?1,?2,?3,?4)",
        )?;
        for (path, kind, modified_at) in entries {
            insert.execute(params![job.id, path, kind, modified_at])?;
        }
        tx.execute(
            "UPDATE colony_environment_folders SET indexed_at=?2,entry_count=?3 WHERE id=?1",
            params![job.id, indexed_at, entries.len()],
        )?;
    }
    Ok(true)
}
