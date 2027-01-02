//! Storage-owned persistence and FTS5 access for scoped knowledge items.
use crate::PResult;
use rusqlite::{OptionalExtension, Transaction, params};
use serde_json::Value;

pub fn index(
    tx: &Transaction<'_>,
    row: i64,
    topic: &str,
    aspect: &str,
    content: &str,
) -> PResult<()> {
    tx.execute("DELETE FROM knowledge_recall_fts WHERE rowid=?", [row])?;
    tx.execute(
        "INSERT INTO knowledge_recall_fts(rowid,topic,aspect,content) VALUES(?,?,?,?)",
        params![row, topic, aspect, content],
    )?;
    Ok(())
}

pub fn clear_index(tx: &Transaction<'_>, row: i64) -> PResult<()> {
    tx.execute("DELETE FROM knowledge_recall_fts WHERE rowid=?", [row])?;
    Ok(())
}

fn scope_placeholders(scopes: &[&str]) -> String {
    (0..scopes.len()).map(|_| "?").collect::<Vec<_>>().join(",")
}

/// A complete knowledge write assembled by the owning plugin layer.
/// Storage owns the transaction, revision fence, history row, and FTS5 index.
pub struct KnowledgeWrite {
    pub id: String,
    pub scope: String,
    pub origin: String,
    pub expected_revision: Option<i64>,
    pub revision: i64,
    pub updated_at: i64,
    pub body: String,
    pub topic: String,
    pub aspect: String,
    pub content: String,
}

#[derive(Clone, Debug)]
pub struct KnowledgeRankedRow {
    pub scope: String,
    pub origin: String,
    pub body: String,
    pub score: f64,
}

#[derive(Clone, Debug)]
pub struct KnowledgeStoredRow {
    pub scope: String,
    pub origin: String,
    pub revision: i64,
    pub body: Option<String>,
}

impl crate::Database {
    pub fn knowledge_task_title(&self, task: &str) -> PResult<String> {
        self.transaction(|tx| {
            Ok(tx.query_row("SELECT title FROM board_tasks WHERE id=?", [task], |row| {
                row.get(0)
            })?)
        })
    }

    pub fn knowledge_source_counts(&self, run: &str) -> PResult<Value> {
        self.transaction(|tx| {
            Ok(tx.query_row(
                "SELECT count(*),
                        count(*) FILTER(WHERE json_extract(body,'$.state')='known'),
                        count(*) FILTER(WHERE json_extract(body,'$.state')='review'),
                        count(*) FILTER(WHERE json_extract(body,'$.state')='open')
                 FROM knowledge_items
                 WHERE body IS NOT NULL AND json_extract(body,'$.source_run')=?",
                [run],
                |row| {
                    Ok(serde_json::json!({
                        "items": row.get::<_, i64>(0)?,
                        "known": row.get::<_, i64>(1)?,
                        "review": row.get::<_, i64>(2)?,
                        "open": row.get::<_, i64>(3)?,
                    }))
                },
            )?)
        })
    }

    pub fn knowledge_row_by_id(&self, id: &str) -> PResult<Option<KnowledgeStoredRow>> {
        let connection = self.lock()?;
        Ok(connection
            .query_row(
                "SELECT scope,origin,revision,body FROM knowledge_items WHERE id=?",
                [id],
                |row| {
                    Ok(KnowledgeStoredRow {
                        scope: row.get(0)?,
                        origin: row.get(1)?,
                        revision: row.get(2)?,
                        body: row.get(3)?,
                    })
                },
            )
            .optional()?)
    }

    pub fn knowledge_row_by_title(
        &self,
        scope: &str,
        title: &str,
    ) -> PResult<Option<(String, KnowledgeStoredRow)>> {
        let connection = self.lock()?;
        Ok(connection
            .query_row(
                "SELECT id,scope,origin,revision,body
                 FROM knowledge_items
                 WHERE scope=?1
                   AND body IS NOT NULL
                   AND (
                     lower(trim(coalesce(json_extract(body,'$.title'),'')))=lower(trim(?2))
                     OR (
                       trim(coalesce(json_extract(body,'$.aspect'),''))=''
                       AND lower(trim(coalesce(json_extract(body,'$.topic'),'')))=lower(trim(?2))
                     )
                   )
                 ORDER BY CASE origin WHEN 'manual' THEN 0 WHEN 'agent' THEN 1 ELSE 2 END,
                          updated_at DESC
                 LIMIT 1",
                params![scope, title],
                |row| {
                    Ok((
                        row.get(0)?,
                        KnowledgeStoredRow {
                            scope: row.get(1)?,
                            origin: row.get(2)?,
                            revision: row.get(3)?,
                            body: row.get(4)?,
                        },
                    ))
                },
            )
            .optional()?)
    }

    pub fn knowledge_exists(&self, scopes: &[&str]) -> PResult<bool> {
        if scopes.is_empty() {
            return Ok(false);
        }
        let connection = self.lock()?;
        let placeholders = scope_placeholders(scopes);
        let sql = format!(
            "SELECT EXISTS(SELECT 1 FROM knowledge_items WHERE scope IN ({placeholders}) AND body IS NOT NULL)"
        );
        let bound: Vec<rusqlite::types::Value> =
            scopes.iter().map(|s| (*s).to_owned().into()).collect();
        Ok(connection.query_row(&sql, rusqlite::params_from_iter(bound), |row| row.get(0))?)
    }

    pub fn knowledge_ranked_rows(
        &self,
        scopes: &[&str],
        expression: &str,
        limit: usize,
    ) -> PResult<Vec<KnowledgeRankedRow>> {
        if scopes.is_empty() || limit == 0 {
            return Ok(Vec::new());
        }
        let connection = self.lock()?;
        let placeholders = scope_placeholders(scopes);
        let sql = format!(
            "SELECT k.scope, k.origin, k.body, bm25(knowledge_recall_fts,10,4,1) AS rank
             FROM knowledge_recall_fts
             JOIN knowledge_items k ON k.rowid=knowledge_recall_fts.rowid
             WHERE knowledge_recall_fts MATCH ?
               AND k.scope IN ({placeholders})
               AND k.body IS NOT NULL
             ORDER BY CASE WHEN k.scope='colony' THEN 0 ELSE 1 END,
                      rank,
                      k.updated_at DESC
             LIMIT ?"
        );
        let mut bound: Vec<rusqlite::types::Value> = Vec::with_capacity(scopes.len() + 2);
        bound.push(expression.to_owned().into());
        for s in scopes {
            bound.push((*s).to_owned().into());
        }
        bound.push((limit as i64).into());
        let mut statement = connection.prepare(&sql)?;
        statement
            .query_map(rusqlite::params_from_iter(bound), |row| {
                Ok(KnowledgeRankedRow {
                    scope: row.get(0)?,
                    origin: row.get(1)?,
                    body: row.get(2)?,
                    score: row.get(3)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()
            .map_err(Into::into)
    }

    pub fn knowledge_list_rows(
        &self,
        scopes: &[&str],
        limit: usize,
        offset: usize,
    ) -> PResult<Vec<(String, String, String)>> {
        if scopes.is_empty() || limit == 0 {
            return Ok(Vec::new());
        }
        let connection = self.lock()?;
        let placeholders = scope_placeholders(scopes);
        let sql = format!(
            "SELECT scope, origin, body
             FROM knowledge_items
             WHERE scope IN ({placeholders}) AND body IS NOT NULL
             ORDER BY updated_at DESC, id
             LIMIT ? OFFSET ?"
        );
        let mut bound: Vec<rusqlite::types::Value> = Vec::with_capacity(scopes.len() + 2);
        for s in scopes {
            bound.push((*s).to_owned().into());
        }
        bound.push((limit as i64).into());
        bound.push((offset as i64).into());
        let mut statement = connection.prepare(&sql)?;
        statement
            .query_map(rusqlite::params_from_iter(bound), |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?))
            })?
            .collect::<Result<Vec<_>, _>>()
            .map_err(Into::into)
    }

    pub fn save_knowledge(&self, write: KnowledgeWrite) -> PResult<()> {
        self.immediate_transaction(|tx| {
            let current: Option<(i64, Option<String>)> = tx
                .query_row(
                    "SELECT revision,body FROM knowledge_items WHERE id=?",
                    [&write.id],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?;
            match (write.expected_revision, current) {
                (None, Some(_)) => return Err(crate::fault(409, "knowledge_changed")),
                (Some(expected), Some((actual, Some(_)))) if expected != actual => {
                    return Err(crate::fault(409, "knowledge_changed"));
                }
                (Some(_), Some((_, None))) | (Some(_), None) => {
                    return Err(crate::fault(404, "knowledge_not_found"));
                }
                (Some(_), Some(_)) | (None, None) => {}
            }
            tx.execute(
                "INSERT INTO knowledge_history(id,revision,body)
                 SELECT id,revision,body FROM knowledge_items WHERE id=? AND body IS NOT NULL",
                [&write.id],
            )?;
            let row: i64 = tx.query_row(
                "INSERT INTO knowledge_items(id,scope,origin,revision,updated_at,body)
                 VALUES(?1,?2,?3,?4,?5,?6)
                 ON CONFLICT(id) DO UPDATE SET
                    scope=excluded.scope,
                    origin=excluded.origin,
                    revision=excluded.revision,
                    updated_at=excluded.updated_at,
                    body=excluded.body
                 RETURNING rowid",
                params![
                    write.id,
                    write.scope,
                    write.origin,
                    write.revision,
                    write.updated_at,
                    write.body
                ],
                |row| row.get(0),
            )?;
            index(tx, row, &write.topic, &write.aspect, &write.content)
        })
    }

    pub fn forget_knowledge(&self, id: &str, expected_revision: i64, at: i64) -> PResult<()> {
        self.immediate_transaction(|tx| {
            let current: Option<(i64, Option<String>, i64)> = tx
                .query_row(
                    "SELECT revision,body,rowid FROM knowledge_items WHERE id=?",
                    [id],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                )
                .optional()?;
            let Some((revision, body, row)) = current else {
                return Err(crate::fault(404, "knowledge_not_found"));
            };
            if body.is_none() {
                return Err(crate::fault(404, "knowledge_not_found"));
            }
            if revision != expected_revision {
                return Err(crate::fault(409, "knowledge_changed"));
            }
            tx.execute("DELETE FROM knowledge_history WHERE id=?", [id])?;
            tx.execute(
                "UPDATE knowledge_items SET body=NULL,revision=revision+1,updated_at=? WHERE id=?",
                params![at, id],
            )?;
            clear_index(tx, row)
        })
    }
}
