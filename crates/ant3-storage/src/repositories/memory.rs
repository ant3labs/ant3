//! Storage-owned persistence and FTS5 index for unified scoped memory records.
use crate::PResult;
use ant3_plugin_api::context::RecordOrigin;
use ant3_plugin_api::text::{fts_or_query, fts_text};
use rusqlite::{OptionalExtension, Transaction, params};

#[derive(Clone, Debug)]
pub struct MemoryRecordRow {
    pub id: String,
    pub scope: String,
    pub origin: String,
    pub kind: String,
    pub topic_scope: String,
    pub title: String,
    pub text: String,
    pub source_run: Option<String>,
    pub evidence: Option<String>,
    pub revision: i64,
    pub confirmations: i64,
    pub created_at: i64,
    pub updated_at: i64,
    pub expires_at: Option<i64>,
}

#[derive(Clone, Debug)]
pub struct MemoryTitleRow {
    pub id: String,
    pub scope: String,
    pub origin: String,
    pub title: String,
    pub updated_at: i64,
}

#[derive(Clone, Debug)]
pub struct MemoryUpsert {
    pub id: String,
    pub scope: String,
    pub origin: String,
    pub kind: String,
    pub topic_scope: String,
    pub title: String,
    pub text: String,
    pub source_run: Option<String>,
    pub evidence: Option<String>,
    pub expected_revision: Option<i64>,
    pub expires_at: Option<i64>,
    pub at: i64,
}

fn index_memory(tx: &Transaction<'_>, rowid: i64, title: &str, text: &str) -> PResult<()> {
    tx.execute("DELETE FROM memory_recall_fts WHERE rowid=?", [rowid])?;
    tx.execute(
        "INSERT INTO memory_recall_fts(rowid,title,content) VALUES(?,?,?)",
        params![rowid, fts_text(title), fts_text(text)],
    )?;
    Ok(())
}

fn clear_memory_index(tx: &Transaction<'_>, rowid: i64) -> PResult<()> {
    tx.execute("DELETE FROM memory_recall_fts WHERE rowid=?", [rowid])?;
    Ok(())
}

fn map_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<MemoryRecordRow> {
    Ok(MemoryRecordRow {
        id: row.get(0)?,
        scope: row.get(1)?,
        origin: row.get(2)?,
        kind: row.get(3)?,
        topic_scope: row.get(4)?,
        title: row.get(5)?,
        text: row.get(6)?,
        source_run: row.get(7)?,
        evidence: row.get(8)?,
        revision: row.get(9)?,
        confirmations: row.get(10)?,
        created_at: row.get(11)?,
        updated_at: row.get(12)?,
        expires_at: row.get(13)?,
    })
}

fn scope_placeholders(scopes: &[&str]) -> String {
    (0..scopes.len()).map(|_| "?").collect::<Vec<_>>().join(",")
}

impl crate::Database {
    pub fn list_memories(
        &self,
        scopes: &[&str],
        query: Option<&str>,
        at: i64,
        limit: usize,
        offset: usize,
    ) -> PResult<Vec<MemoryRecordRow>> {
        if scopes.is_empty() || limit == 0 {
            return Ok(Vec::new());
        }
        self.transaction(|tx| {
            let placeholders = scope_placeholders(scopes);
            if let Some(q) = query.map(str::trim).filter(|q| !q.is_empty())
                && let Some(expr) = fts_or_query(q, 64)
            {
                let sql = format!(
                    "SELECT m.id,m.scope,m.origin,m.kind,m.topic_scope,m.title,m.text,
                            m.source_run,m.evidence,m.revision,m.confirmations,m.created_at,
                            m.updated_at,m.expires_at
                     FROM memory_recall_fts
                     JOIN memory_records m ON m.rowid=memory_recall_fts.rowid
                     WHERE memory_recall_fts MATCH ?
                       AND m.scope IN ({placeholders})
                       AND m.text IS NOT NULL
                       AND (m.expires_at IS NULL OR m.expires_at>?)
                     ORDER BY CASE WHEN m.scope='colony' THEN 0 ELSE 1 END,
                              bm25(memory_recall_fts,8,1),
                              m.updated_at DESC,
                              m.id
                     LIMIT ? OFFSET ?"
                );
                let mut bound: Vec<rusqlite::types::Value> = Vec::with_capacity(scopes.len() + 4);
                bound.push(expr.into());
                for s in scopes {
                    bound.push((*s).to_owned().into());
                }
                bound.push(at.into());
                bound.push((limit as i64).into());
                bound.push((offset as i64).into());
                let mut stmt = tx.prepare(&sql)?;
                let rows = stmt
                    .query_map(rusqlite::params_from_iter(bound), map_row)?
                    .collect::<Result<Vec<_>, _>>()?;
                return Ok(rows);
            }

            let sql = format!(
                "SELECT id,scope,origin,kind,topic_scope,title,text,
                        source_run,evidence,revision,confirmations,created_at,
                        updated_at,expires_at
                 FROM memory_records
                 WHERE scope IN ({placeholders})
                   AND text IS NOT NULL
                   AND (expires_at IS NULL OR expires_at>?)
                 ORDER BY updated_at DESC, title COLLATE NOCASE, id
                 LIMIT ? OFFSET ?"
            );
            let mut bound: Vec<rusqlite::types::Value> = Vec::with_capacity(scopes.len() + 3);
            for s in scopes {
                bound.push((*s).to_owned().into());
            }
            bound.push(at.into());
            bound.push((limit as i64).into());
            bound.push((offset as i64).into());
            let mut stmt = tx.prepare(&sql)?;
            Ok(stmt
                .query_map(rusqlite::params_from_iter(bound), map_row)?
                .collect::<Result<Vec<_>, _>>()?)
        })
    }

    pub fn list_memory_titles(
        &self,
        scopes: &[&str],
        at: i64,
        limit: usize,
    ) -> PResult<Vec<MemoryTitleRow>> {
        if scopes.is_empty() || limit == 0 {
            return Ok(Vec::new());
        }
        self.transaction(|tx| {
            let placeholders = scope_placeholders(scopes);
            let sql = format!(
                "SELECT id,scope,origin,title,updated_at
                 FROM memory_records
                 WHERE scope IN ({placeholders})
                   AND text IS NOT NULL
                   AND (expires_at IS NULL OR expires_at>?)
                 ORDER BY CASE WHEN scope='colony' THEN 0 ELSE 1 END,
                          CASE origin WHEN 'manual' THEN 0 WHEN 'agent' THEN 1 ELSE 2 END,
                          updated_at DESC,
                          id
                 LIMIT ?"
            );
            let mut bound: Vec<rusqlite::types::Value> = Vec::with_capacity(scopes.len() + 2);
            for s in scopes {
                bound.push((*s).to_owned().into());
            }
            bound.push(at.into());
            bound.push((limit as i64).into());
            let mut stmt = tx.prepare(&sql)?;
            Ok(stmt
                .query_map(rusqlite::params_from_iter(bound), |row| {
                    Ok(MemoryTitleRow {
                        id: row.get(0)?,
                        scope: row.get(1)?,
                        origin: row.get(2)?,
                        title: row.get(3)?,
                        updated_at: row.get(4)?,
                    })
                })?
                .collect::<Result<Vec<_>, _>>()?)
        })
    }

    pub fn get_memory(&self, id: &str, at: i64) -> PResult<Option<MemoryRecordRow>> {
        self.transaction(|tx| {
            Ok(tx
                .query_row(
                    "SELECT id,scope,origin,kind,topic_scope,title,text,
                            source_run,evidence,revision,confirmations,created_at,
                            updated_at,expires_at
                     FROM memory_records
                     WHERE id=? AND text IS NOT NULL AND (expires_at IS NULL OR expires_at>?)",
                    params![id, at],
                    map_row,
                )
                .optional()?)
        })
    }

    pub fn get_memory_by_title(
        &self,
        scope: &str,
        title: &str,
        at: i64,
    ) -> PResult<Option<MemoryRecordRow>> {
        self.transaction(|tx| {
            Ok(tx
                .query_row(
                    "SELECT id,scope,origin,kind,topic_scope,title,text,
                            source_run,evidence,revision,confirmations,created_at,
                            updated_at,expires_at
                     FROM memory_records
                     WHERE scope=? AND title=? COLLATE NOCASE AND text IS NOT NULL
                       AND (expires_at IS NULL OR expires_at>?)",
                    params![scope, title, at],
                    map_row,
                )
                .optional()?)
        })
    }

    pub fn upsert_memory(
        &self,
        write: &MemoryUpsert,
        max_documents: usize,
        total_bytes: usize,
    ) -> PResult<MemoryRecordRow> {
        self.immediate_transaction(|tx| {
            let incoming_origin = RecordOrigin::parse(&write.origin)
                .ok_or_else(|| crate::fault(400, "invalid_memory_origin"))?;

            let existing: Option<(i64, String, String, Option<String>, i64, i64)> = tx
                .query_row(
                    "SELECT rowid,scope,origin,text,revision,created_at
                     FROM memory_records WHERE id=?",
                    [&write.id],
                    |row| {
                        Ok((
                            row.get(0)?,
                            row.get(1)?,
                            row.get(2)?,
                            row.get(3)?,
                            row.get(4)?,
                            row.get(5)?,
                        ))
                    },
                )
                .optional()?;

            if let Some((_, _, ref old_origin_str, ref old_text, old_rev, _)) = existing {
                if let Some(expected) = write.expected_revision
                    && expected != old_rev
                {
                    return Err(crate::fault(409, "memory_changed"));
                }
                if old_text.is_some()
                    && let Some(old_origin) = RecordOrigin::parse(old_origin_str)
                    && !incoming_origin.can_overwrite(old_origin)
                {
                    return Err(crate::fault(409, "memory_protected_by_manual"));
                }
            } else if write.expected_revision.is_some() {
                return Err(crate::fault(404, "memory_not_found"));
            }

            // Enforce title uniqueness within the same scope for active manual/agent documents.
            let title_taken: bool = tx.query_row(
                "SELECT EXISTS(
                    SELECT 1 FROM memory_records
                    WHERE scope=? AND id<>? AND title=? COLLATE NOCASE AND text IS NOT NULL
                      AND (expires_at IS NULL OR expires_at>?)
                 )",
                params![write.scope, write.id, write.title, write.at],
                |row| row.get(0),
            )?;
            if title_taken {
                return Err(crate::fault(409, "memory_title_taken"));
            }

            // Enforce per-scope quota for non-auto records.
            if incoming_origin != RecordOrigin::Auto {
                let (count, bytes): (i64, i64) = tx.query_row(
                    "SELECT count(*), coalesce(sum(length(cast(title AS blob))+length(cast(text AS blob))), 0)
                     FROM memory_records
                     WHERE scope=? AND id<>? AND origin!='auto' AND text IS NOT NULL",
                    params![write.scope, write.id],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )?;
                if count as usize >= max_documents
                    || (bytes as usize) + write.title.len() + write.text.len() > total_bytes
                {
                    return Err(crate::fault(400, "memory_limit_exceeded"));
                }
            }

            let rowid: i64 = if existing.is_some() {
                tx.query_row(
                    "UPDATE memory_records
                     SET scope=?2, origin=?3, kind=?4, topic_scope=?5, title=?6, text=?7,
                         source_run=coalesce(?8, source_run),
                         evidence=coalesce(?9, evidence),
                         revision=revision+1,
                         updated_at=?10,
                         expires_at=?11
                     WHERE id=?1
                     RETURNING rowid",
                    params![
                        write.id,
                        write.scope,
                        write.origin,
                        write.kind,
                        write.topic_scope,
                        write.title,
                        write.text,
                        write.source_run,
                        write.evidence,
                        write.at,
                        write.expires_at,
                    ],
                    |row| row.get(0),
                )?
            } else {
                tx.query_row(
                    "INSERT INTO memory_records(
                         id,scope,origin,kind,topic_scope,title,text,
                         source_run,evidence,revision,confirmations,created_at,updated_at,expires_at
                     ) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,1,1,?10,?10,?11)
                     RETURNING rowid",
                    params![
                        write.id,
                        write.scope,
                        write.origin,
                        write.kind,
                        write.topic_scope,
                        write.title,
                        write.text,
                        write.source_run,
                        write.evidence,
                        write.at,
                        write.expires_at,
                    ],
                    |row| row.get(0),
                )?
            };

            index_memory(tx, rowid, &write.title, &write.text)?;

            tx.query_row(
                "SELECT id,scope,origin,kind,topic_scope,title,text,
                        source_run,evidence,revision,confirmations,created_at,
                        updated_at,expires_at
                 FROM memory_records WHERE id=?",
                [&write.id],
                map_row,
            )
            .map_err(Into::into)
        })
    }

    pub fn delete_memory(
        &self,
        id: &str,
        expected_revision: Option<i64>,
        at: i64,
    ) -> PResult<()> {
        self.immediate_transaction(|tx| {
            let existing: Option<(i64, String, Option<String>, i64)> = tx
                .query_row(
                    "SELECT rowid,origin,text,revision FROM memory_records WHERE id=?",
                    [id],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
                )
                .optional()?;
            let Some((rowid, origin, text, revision)) = existing else {
                return Ok(());
            };
            if text.is_none() {
                return Ok(());
            }
            if let Some(expected) = expected_revision
                && expected != revision
            {
                return Err(crate::fault(409, "memory_changed"));
            }
            clear_memory_index(tx, rowid)?;
            if origin == "auto" {
                // Keep tombstone so auto-learning does not resurrect forgotten lessons.
                tx.execute(
                    "UPDATE memory_records
                     SET text=NULL, source_run=NULL, evidence=NULL, expires_at=NULL,
                         confirmations=0, revision=revision+1, updated_at=?2
                     WHERE id=?1",
                    params![id, at],
                )?;
            } else {
                tx.execute("DELETE FROM memory_records WHERE id=?", [id])?;
            }
            Ok(())
        })
    }

    pub fn save_auto_memories(&self, rows: &[MemoryUpsert], at: i64) -> PResult<usize> {
        self.immediate_transaction(|tx| {
            let mut saved = 0usize;
            struct ExistingAutoRow {
                rowid: i64,
                origin: String,
                text: Option<String>,
                source_run: Option<String>,
                updated_at: i64,
            }
            for row in rows {
                let existing: Option<ExistingAutoRow> = tx
                    .query_row(
                        "SELECT rowid,origin,text,source_run,updated_at
                         FROM memory_records WHERE id=?",
                        [&row.id],
                        |r| {
                            Ok(ExistingAutoRow {
                                rowid: r.get(0)?,
                                origin: r.get(1)?,
                                text: r.get(2)?,
                                source_run: r.get(3)?,
                                updated_at: r.get(4)?,
                            })
                        },
                    )
                    .optional()?;
                let rowid: Option<i64> = match existing {
                    None => {
                        let id = tx.query_row(
                            "INSERT INTO memory_records(
                                 id,scope,origin,kind,topic_scope,title,text,
                                 source_run,evidence,revision,confirmations,created_at,updated_at,expires_at
                             ) VALUES(?1,?2,'auto',?3,?4,?5,?6,?7,?8,1,1,?9,?9,?10)
                             RETURNING rowid",
                            params![
                                row.id,
                                row.scope,
                                row.kind,
                                row.topic_scope,
                                row.title,
                                row.text,
                                row.source_run,
                                row.evidence,
                                row.at,
                                row.expires_at,
                            ],
                            |r| r.get(0),
                        )?;
                        Some(id)
                    }
                    Some(ExistingAutoRow {
                        rowid,
                        origin,
                        text: Some(old_text),
                        source_run: old_run,
                        updated_at: old_updated,
                    }) if origin == "auto"
                        && old_run.as_deref() != row.source_run.as_deref()
                        && old_updated < row.at =>
                    {
                        tx.execute(
                            "UPDATE memory_records
                             SET title=?2, text=?3, source_run=?4, evidence=?5,
                                 updated_at=?6, expires_at=?7, revision=revision+1,
                                 confirmations=CASE WHEN ?8 THEN confirmations+1 ELSE 1 END
                             WHERE id=?1",
                            params![
                                row.id,
                                row.title,
                                row.text,
                                row.source_run,
                                row.evidence,
                                row.at,
                                row.expires_at,
                                old_text == row.text,
                            ],
                        )?;
                        Some(rowid)
                    }
                    _ => None,
                };
                if let Some(rowid) = rowid {
                    index_memory(tx, rowid, &row.title, &row.text)?;
                    saved += 1;
                }
            }
            prune_auto_memories(tx, at)?;
            Ok(saved)
        })
    }

    pub fn learning_requests(&self, run: &str) -> PResult<Vec<String>> {
        self.transaction(|tx| {
            let mut board_stmt = tx.prepare(
                "SELECT i.text FROM task_inputs i JOIN board_members b ON b.root_id=i.root_id
                 JOIN run_input_cursors c ON c.run_id=b.run_id
                 WHERE b.run_id=? AND (i.run_id IS NULL OR i.run_id=b.run_id) AND i.seq<=c.seq
                 ORDER BY i.seq DESC LIMIT 2",
            )?;
            let board_rows: Vec<String> = board_stmt
                .query_map([run], |row| row.get(0))?
                .collect::<Result<Vec<_>, _>>()?;
            if !board_rows.is_empty() {
                return Ok(board_rows);
            }
            // Workshop direct chat runs are not in `board_members`; include at most 2 recent
            // turns from the same instance strictly as read-only disambiguation context.
            let mut chat_stmt = tx.prepare(
                "SELECT input, coalesce(json_extract(report,'$.output'),'')
                 FROM runs
                 WHERE instance_id=(SELECT instance_id FROM runs WHERE id=?1)
                   AND id<>?1
                   AND created_at<=(SELECT created_at FROM runs WHERE id=?1)
                 ORDER BY created_at DESC
                 LIMIT 2",
            )?;
            let rows = chat_stmt
                .query_map([run], |row| {
                    let input: String = row.get(0)?;
                    let output: String = row.get(1)?;
                    if output.trim().is_empty() {
                        Ok(format!("User: {input}"))
                    } else {
                        let clipped: String = output.chars().take(240).collect();
                        Ok(format!("User: {input}\nAssistant: {clipped}"))
                    }
                })?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(rows)
        })
    }
}

fn prune_auto_memories(tx: &Transaction<'_>, at: i64) -> PResult<()> {
    let mut stmt = tx.prepare(
        "SELECT rowid FROM memory_records
         WHERE origin='auto' AND text IS NOT NULL AND (
             (expires_at IS NOT NULL AND expires_at<=?)
             OR id IN (
                 SELECT id FROM memory_records
                 WHERE origin='auto' AND text IS NOT NULL
                 ORDER BY updated_at DESC, id
                 LIMIT -1 OFFSET 256
             )
         )",
    )?;
    let stale: Vec<i64> = stmt
        .query_map([at], |row| row.get(0))?
        .collect::<Result<Vec<_>, _>>()?;
    drop(stmt);
    for rowid in stale {
        clear_memory_index(tx, rowid)?;
        tx.execute("DELETE FROM memory_records WHERE rowid=?", [rowid])?;
    }
    Ok(())
}
