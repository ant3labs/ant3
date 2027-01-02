//! Storage-owned persistence and incremental FTS5 content index for authorized workspace folders.
use crate::PResult;
use ant3_plugin_api::environment::{KnownFile, KnownFiles, Scan};
use ant3_plugin_api::text::{fts_or_query, fts_text};
use rusqlite::{OptionalExtension, Transaction, params};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashSet};
use std::path::Path;

#[derive(Debug)]
pub struct FolderRecord {
    pub id: String,
    pub path: String,
    pub state: String,
    pub indexed_at: Option<i64>,
    pub entry_count: usize,
    pub error: Option<String>,
}

#[derive(Debug)]
pub struct ScanJobRecord {
    pub id: String,
    pub root: String,
    pub generation: i64,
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

    pub fn colony_folder_known_files(&self, folder_id: &str) -> PResult<KnownFiles> {
        self.transaction(|tx| {
            let mut stmt = tx.prepare(
                "SELECT path, modified_at, modified_ns, size, content_indexed, content_hash
                 FROM colony_environment_entries
                 WHERE folder_id=?1 AND kind='file'",
            )?;
            let mut map = BTreeMap::new();
            let rows = stmt.query_map([folder_id], |row| {
                let path: String = row.get(0)?;
                let modified_at: Option<i64> = row.get(1)?;
                let modified_ns: Option<i64> = row.get(2)?;
                let size: Option<i64> = row.get(3)?;
                let content_indexed: i64 = row.get(4)?;
                let content_hash: Option<String> = row.get(5)?;
                Ok((
                    path,
                    KnownFile {
                        modified_at,
                        modified_ns,
                        size: size.and_then(|v| u64::try_from(v).ok()),
                        content_indexed: content_indexed != 0,
                        content_hash,
                    },
                ))
            })?;
            for row in rows {
                let (path, info) = row?;
                map.insert(path, info);
            }
            Ok(map)
        })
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
        scan: Option<&Scan>,
    ) -> PResult<bool> {
        self.immediate_transaction(|tx| finish_scan(tx, job, state, error, indexed_at, scan))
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
    tx.execute(
        "DELETE FROM colony_environment_fts
         WHERE rowid IN (SELECT rowid FROM colony_environment_chunks WHERE folder_id=?1)",
        [id],
    )?;
    tx.execute("DELETE FROM colony_environment_folders WHERE id=?1", [id])?;
    Ok(())
}

fn make_snippet(text: &str, query: &str) -> String {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let max_chars = 360;
    if trimmed.chars().count() <= max_chars {
        return trimmed.to_owned();
    }
    let lower = trimmed.to_lowercase();
    let needle = query
        .split_whitespace()
        .find(|w| w.chars().count() >= 2)
        .map(|w| w.to_lowercase());
    let byte_pos = needle.as_deref().and_then(|n| lower.find(n)).unwrap_or(0);
    let char_pos = trimmed[..byte_pos].chars().count();
    let start = char_pos.saturating_sub(80);
    let snippet: String = trimmed.chars().skip(start).take(max_chars).collect();
    if start > 0 {
        format!("…{snippet}…")
    } else {
        format!("{snippet}…")
    }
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
    let trimmed = query.trim();

    // Non-empty query and not count_only: use FTS5 over both path tokens and file content chunks.
    if !count_only
        && !trimmed.is_empty()
        && let Some(expr) = fts_or_query(trimmed, 48)
    {
        let mut statement = tx.prepare(
            "SELECT e.folder_id, f.path, e.path, e.kind, e.modified_at, e.size,
                    c.line_start, c.line_end, c.text,
                    bm25(colony_environment_fts, 8, 1) AS rank
             FROM colony_environment_fts
             JOIN colony_environment_chunks c ON c.rowid = colony_environment_fts.rowid
             JOIN colony_environment_entries e ON e.folder_id = c.folder_id AND e.path = c.path
             JOIN colony_environment_folders f ON f.id = e.folder_id
             WHERE colony_environment_fts MATCH ?1
               AND (?2 IS NULL OR e.folder_id = ?2)
               AND (?3 IS NULL OR e.kind = ?3)
               AND (?4 IS NULL OR e.modified_at >= ?4)
               AND (?5 IS NULL OR e.modified_at < ?5)
               AND (?6 = '[]' OR (e.kind = 'file' AND EXISTS (
                    SELECT 1 FROM json_each(?6)
                    WHERE lower(substr(e.path, -length(value)-1)) = '.' || value)))
             ORDER BY rank, e.folder_id, e.path, c.chunk_index
             LIMIT ?7 OFFSET ?8",
        )?;
        let rows = statement.query_map(
            params![
                expr,
                folder_id,
                kind,
                modified_since,
                modified_before,
                extensions,
                page_size + 1,
                offset
            ],
            |row| {
                let path: String = row.get(2)?;
                let line_start: i64 = row.get(6)?;
                let line_end: i64 = row.get(7)?;
                let chunk_text: String = row.get(8)?;
                let snippet = make_snippet(&chunk_text, trimmed);
                let mut item = json!({
                    "folder_id": row.get::<_, String>(0)?,
                    "folder": row.get::<_, String>(1)?,
                    "path": path,
                    "name": Path::new(&path).file_name().and_then(|name| name.to_str()),
                    "kind": row.get::<_, String>(3)?,
                    "modified_at": row.get::<_, Option<i64>>(4)?,
                    "size": row.get::<_, Option<i64>>(5)?,
                });
                if !snippet.is_empty() {
                    item["line_start"] = json!(line_start);
                    item["line_end"] = json!(line_end);
                    item["snippet"] = json!(snippet);
                }
                Ok(item)
            },
        )?;
        let mut entries: Vec<_> = rows.collect::<rusqlite::Result<_>>()?;
        let next_offset = (entries.len() > page_size).then_some(offset + page_size);
        entries.truncate(page_size);
        if !entries.is_empty() || offset > 0 {
            return Ok(json!({"entries": entries, "next_offset": next_offset}));
        }
    }

    // Empty query, count_only, or fallback substring path search.
    let filter = "FROM colony_environment_entries e JOIN colony_environment_folders f ON f.id=e.folder_id
         WHERE (?1 IS NULL OR e.folder_id=?1)
           AND (?2='' OR instr(lower(e.path),lower(?2))>0 OR instr(lower(f.path),lower(?2))>0)
           AND (?3 IS NULL OR e.kind=?3)
           AND (?4 IS NULL OR e.modified_at>=?4) AND (?5 IS NULL OR e.modified_at<?5)
           AND (?6='[]' OR (e.kind='file' AND EXISTS
                (SELECT 1 FROM json_each(?6) WHERE lower(substr(e.path,-length(value)-1))='.'||value)))";
    let filters = params![
        folder_id,
        trimmed,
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
        return Ok(json!({"indexed_matches": count, "incomplete_folders": incomplete}));
    }
    let mut statement = tx.prepare(&format!(
        "SELECT e.folder_id,f.path,e.path,e.kind,e.modified_at,e.size {filter}
         ORDER BY e.folder_id,e.path LIMIT ?7 OFFSET ?8"
    ))?;
    let rows = statement.query_map(
        params![
            folder_id,
            trimmed,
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
                "size": row.get::<_, Option<i64>>(5)?,
            }))
        },
    )?;
    let mut entries: Vec<_> = rows.collect::<rusqlite::Result<_>>()?;
    let next_offset = (entries.len() > page_size).then_some(offset + page_size);
    entries.truncate(page_size);
    Ok(json!({"entries": entries, "next_offset": next_offset}))
}

pub fn recover_scans(tx: &Transaction<'_>) -> PResult<()> {
    tx.execute(
        "UPDATE colony_environment_folders SET state='queued' WHERE state='scanning'",
        [],
    )?;
    Ok(())
}

pub fn take_scan(tx: &Transaction<'_>) -> PResult<Option<ScanJobRecord>> {
    Ok(tx
        .query_row(
            "UPDATE colony_environment_folders SET state='scanning'
             WHERE id=(SELECT id FROM colony_environment_folders WHERE state='queued' ORDER BY rowid LIMIT 1)
             RETURNING id,path,generation",
            [],
            |row| {
                Ok(ScanJobRecord {
                    id: row.get(0)?,
                    root: row.get(1)?,
                    generation: row.get(2)?,
                })
            },
        )
        .optional()?)
}

fn delete_path_chunks(tx: &Transaction<'_>, folder_id: &str, path: &str) -> PResult<()> {
    tx.execute(
        "DELETE FROM colony_environment_fts
         WHERE rowid IN (SELECT rowid FROM colony_environment_chunks WHERE folder_id=?1 AND path=?2)",
        params![folder_id, path],
    )?;
    tx.execute(
        "DELETE FROM colony_environment_chunks WHERE folder_id=?1 AND path=?2",
        params![folder_id, path],
    )?;
    Ok(())
}

pub fn finish_scan(
    tx: &Transaction<'_>,
    job: &ScanJobRecord,
    state: &str,
    error: Option<&str>,
    indexed_at: Option<i64>,
    scan: Option<&Scan>,
) -> PResult<bool> {
    let matched = tx.execute(
        "UPDATE colony_environment_folders SET state=?3,error=?4
         WHERE id=?1 AND generation=?2 AND state='scanning'",
        params![job.id, job.generation, state, error],
    )?;
    if matched == 0 {
        return Ok(false);
    }
    if let (Some(indexed_at), Some(scan)) = (indexed_at, scan) {
        // Identify existing entries and paths that already have chunk rows.
        let mut prev_paths = HashSet::new();
        {
            let mut stmt = tx.prepare(
                "SELECT path FROM colony_environment_entries WHERE folder_id=?1",
            )?;
            let rows = stmt.query_map([&job.id], |row| row.get::<_, String>(0))?;
            for path in rows {
                prev_paths.insert(path?);
            }
        }
        let mut chunked_paths = HashSet::new();
        {
            let mut stmt = tx.prepare(
                "SELECT DISTINCT path FROM colony_environment_chunks WHERE folder_id=?1",
            )?;
            let rows = stmt.query_map([&job.id], |row| row.get::<_, String>(0))?;
            for path in rows {
                chunked_paths.insert(path?);
            }
        }

        let new_paths: HashSet<&str> = scan.entries.iter().map(|e| e.path.as_str()).collect();
        // Remove deleted entries and their chunks/FTS rows.
        for old_path in &prev_paths {
            if !new_paths.contains(old_path.as_str()) {
                delete_path_chunks(tx, &job.id, old_path)?;
                tx.execute(
                    "DELETE FROM colony_environment_entries WHERE folder_id=?1 AND path=?2",
                    params![job.id, old_path],
                )?;
            }
        }

        // Upsert current entries.
        let mut upsert_entry = tx.prepare(
            "INSERT INTO colony_environment_entries(folder_id,path,kind,modified_at,modified_ns,size,content_indexed,content_hash)
             VALUES(?1,?2,?3,?4,?5,?6,?7,?8)
             ON CONFLICT(folder_id,path) DO UPDATE SET
                kind=excluded.kind,
                modified_at=excluded.modified_at,
                modified_ns=excluded.modified_ns,
                size=excluded.size,
                content_indexed=excluded.content_indexed,
                content_hash=excluded.content_hash",
        )?;
        for entry in &scan.entries {
            let size_i64 = entry.size.and_then(|v| i64::try_from(v).ok());
            upsert_entry.execute(params![
                job.id,
                entry.path,
                entry.kind.as_str(),
                entry.modified_at,
                entry.modified_ns,
                size_i64,
                i64::from(entry.content_indexed),
                entry.content_hash,
            ])?;
        }
        drop(upsert_entry);

        // Group newly extracted chunks by path.
        let reindexed: HashSet<&str> = scan.reindexed_paths.iter().map(String::as_str).collect();
        let mut chunks_by_path: BTreeMap<&str, Vec<&ant3_plugin_api::environment::FileChunk>> =
            BTreeMap::new();
        for chunk in &scan.chunks {
            chunks_by_path.entry(chunk.path.as_str()).or_default().push(chunk);
        }

        let folder_name = Path::new(&job.root)
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(&job.root);

        // Reindex only paths whose content changed or that have no chunk/FTS row yet.
        let mut insert_chunk = tx.prepare(
            "INSERT INTO colony_environment_chunks(folder_id,path,chunk_index,line_start,line_end,text)
             VALUES(?1,?2,?3,?4,?5,?6) RETURNING rowid",
        )?;
        let mut insert_fts = tx.prepare(
            "INSERT INTO colony_environment_fts(rowid,path_tokens,content_tokens) VALUES(?1,?2,?3)",
        )?;

        for entry in &scan.entries {
            let path = entry.path.as_str();
            let needs_reindex = reindexed.contains(path) || !chunked_paths.contains(path);
            if !needs_reindex {
                continue;
            }
            delete_path_chunks(tx, &job.id, path)?;
            let path_tok = fts_text(&format!("{folder_name} {path}"));
            if let Some(chunks) = chunks_by_path.get(path)
                && !chunks.is_empty()
            {
                for chunk in chunks {
                    let rowid: i64 = insert_chunk.query_row(
                        params![
                            job.id,
                            path,
                            chunk.chunk_index as i64,
                            chunk.line_start as i64,
                            chunk.line_end as i64,
                            chunk.text,
                        ],
                        |row| row.get(0),
                    )?;
                    let content_tok = fts_text(&chunk.text);
                    insert_fts.execute(params![rowid, path_tok, content_tok])?;
                }
            } else {
                // Directory or binary/non-text file: store path-only row so path search still hits FTS5.
                let rowid: i64 = insert_chunk.query_row(
                    params![job.id, path, 0i64, 0i64, 0i64, ""],
                    |row| row.get(0),
                )?;
                insert_fts.execute(params![rowid, path_tok, ""])?;
            }
        }
        drop(insert_chunk);
        drop(insert_fts);

        tx.execute(
            "UPDATE colony_environment_folders SET indexed_at=?2,entry_count=?3 WHERE id=?1",
            params![job.id, indexed_at, scan.entries.len() as i64],
        )?;
    }
    Ok(true)
}
