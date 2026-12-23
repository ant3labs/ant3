//! Storage-owned persistence and FTS access for colony knowledge.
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
    tx.execute("DELETE FROM colony_recall WHERE rowid=?", [row])?;
    tx.execute(
        "INSERT INTO colony_recall(rowid,topic,aspect,content) VALUES(?,?,?,?)",
        params![row, topic, aspect, content],
    )?;
    Ok(())
}

pub fn clear_index(tx: &Transaction<'_>, row: i64) -> PResult<()> {
    tx.execute("DELETE FROM colony_recall WHERE rowid=?", [row])?;
    Ok(())
}

pub fn has_knowledge(tx: &Transaction<'_>) -> PResult<bool> {
    Ok(tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM colony_knowledge WHERE body IS NOT NULL)",
        [],
        |row| row.get(0),
    )?)
}

pub fn ranked_bodies(tx: &Transaction<'_>, expression: &str) -> PResult<Vec<String>> {
    let mut statement = tx.prepare(
        "SELECT k.body FROM colony_recall JOIN colony_knowledge k ON k.rowid=colony_recall.rowid
         WHERE colony_recall MATCH ? ORDER BY bm25(colony_recall,10,4,1),k.updated_at DESC LIMIT 96",
    )?;
    statement
        .query_map([expression], |row| row.get(0))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(Into::into)
}

impl crate::Database {
    pub fn knowledge_task_title(&self, task: &str) -> PResult<String> {
        self.transaction(|tx| task_title(tx, task))
    }

    pub fn knowledge_source_counts(&self, run: &str) -> PResult<Value> {
        self.transaction(|tx| source_counts(tx, run))
    }

    pub fn knowledge_body_by_id(&self, id: &str) -> PResult<Option<Option<String>>> {
        let connection = self.lock()?;
        Ok(connection
            .query_row(
                "SELECT body FROM colony_knowledge WHERE id=?",
                [id],
                |row| row.get(0),
            )
            .optional()?)
    }

    pub fn learning_requests(&self, run: &str) -> PResult<Vec<String>> {
        self.transaction(|tx| learning_requests(tx, run))
    }

    pub fn live_workshop_facts(&self, since: i64) -> PResult<Vec<(String, String)>> {
        self.transaction(|tx| live_workshop_facts(tx, since))
    }

    pub fn private_memory(&self, at: i64) -> PResult<Vec<PrivateMemoryRecord>> {
        self.transaction(|tx| private_memory(tx, at))
    }

    pub fn knowledge_exists(&self) -> PResult<bool> {
        let connection = self.lock()?;
        Ok(connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM colony_knowledge WHERE body IS NOT NULL)",
            [],
            |row| row.get(0),
        )?)
    }

    pub fn knowledge_ranked_bodies(&self, expression: &str) -> PResult<Vec<String>> {
        let connection = self.lock()?;
        let mut statement = connection.prepare(
            "SELECT k.body FROM colony_recall JOIN colony_knowledge k ON k.rowid=colony_recall.rowid
             WHERE colony_recall MATCH ? ORDER BY bm25(colony_recall,10,4,1),k.updated_at DESC LIMIT 96",
        )?;
        statement
            .query_map([expression], |row| row.get(0))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(Into::into)
    }

    pub fn knowledge_list_bodies(&self, limit: usize, offset: usize) -> PResult<Vec<String>> {
        let connection = self.lock()?;
        let mut statement = connection.prepare(
            "SELECT body FROM colony_knowledge WHERE body IS NOT NULL ORDER BY updated_at DESC,id LIMIT ? OFFSET ?",
        )?;
        statement
            .query_map(params![limit, offset], |row| row.get(0))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(Into::into)
    }
}

pub fn body_by_id(tx: &Transaction<'_>, id: &str) -> PResult<Option<Option<String>>> {
    Ok(tx
        .query_row(
            "SELECT body FROM colony_knowledge WHERE id=?",
            [id],
            |row| row.get(0),
        )
        .optional()?)
}

pub fn list_bodies(tx: &Transaction<'_>, limit: usize, offset: usize) -> PResult<Vec<String>> {
    let mut statement = tx.prepare(
        "SELECT body FROM colony_knowledge WHERE body IS NOT NULL ORDER BY updated_at DESC,id LIMIT ? OFFSET ?",
    )?;
    statement
        .query_map(params![limit, offset], |row| row.get(0))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(Into::into)
}

#[allow(clippy::too_many_arguments)]
pub fn save(
    tx: &Transaction<'_>,
    id: &str,
    revision: i64,
    updated_at: i64,
    body: &str,
    topic: &str,
    aspect: &str,
    content: &str,
) -> PResult<()> {
    tx.execute(
        "INSERT INTO colony_knowledge_history(id,revision,body) SELECT id,revision,body FROM colony_knowledge WHERE id=? AND body IS NOT NULL",
        [id],
    )?;
    let row: i64 = tx.query_row(
        "INSERT INTO colony_knowledge(id,revision,updated_at,body) VALUES(?,?,?,?)
         ON CONFLICT(id) DO UPDATE SET revision=excluded.revision,updated_at=excluded.updated_at,body=excluded.body RETURNING rowid",
        params![id, revision, updated_at, body],
        |row| row.get(0),
    )?;
    index(tx, row, topic, aspect, content)
}

/// A complete knowledge write assembled by the owning business layer.
/// Storage keeps the serialized body opaque while owning the transaction,
/// revision fence, history row and search index.
pub struct KnowledgeWrite {
    pub id: String,
    pub expected_revision: Option<i64>,
    pub revision: i64,
    pub updated_at: i64,
    pub body: String,
    pub topic: String,
    pub aspect: String,
    pub content: String,
}

impl crate::Database {
    pub fn save_knowledge(&self, write: KnowledgeWrite) -> PResult<()> {
        self.immediate_transaction(|tx| {
            let current: Option<(i64, Option<String>)> = tx
                .query_row(
                    "SELECT revision,body FROM colony_knowledge WHERE id=?",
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
            save(
                tx,
                &write.id,
                write.revision,
                write.updated_at,
                &write.body,
                &write.topic,
                &write.aspect,
                &write.content,
            )
        })
    }

    pub fn forget_knowledge(&self, id: &str, expected_revision: i64, at: i64) -> PResult<()> {
        self.immediate_transaction(|tx| {
            let current: Option<(i64, Option<String>, i64)> = tx
                .query_row(
                    "SELECT revision,body,rowid FROM colony_knowledge WHERE id=?",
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
            clear_body(tx, id, at)?;
            clear_index(tx, row)
        })
    }
}

pub fn current_body(tx: &Transaction<'_>, id: &str) -> PResult<Option<(i64, String)>> {
    Ok(tx
        .query_row(
            "SELECT rowid,body FROM colony_knowledge WHERE id=? AND body IS NOT NULL",
            [id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?)
}

pub fn clear_body(tx: &Transaction<'_>, id: &str, at: i64) -> PResult<()> {
    tx.execute("DELETE FROM colony_knowledge_history WHERE id=?", [id])?;
    tx.execute(
        "UPDATE colony_knowledge SET body=NULL,revision=revision+1,updated_at=? WHERE id=?",
        params![at, id],
    )?;
    Ok(())
}

pub fn task_title(tx: &Transaction<'_>, task: &str) -> PResult<String> {
    Ok(
        tx.query_row("SELECT title FROM board_tasks WHERE id=?", [task], |row| {
            row.get(0)
        })?,
    )
}

pub fn source_counts(tx: &Transaction<'_>, run: &str) -> PResult<Value> {
    Ok(tx.query_row(
        "SELECT count(*),count(*) FILTER(WHERE json_extract(body,'$.state')='known'),count(*) FILTER(WHERE json_extract(body,'$.state')='review'),count(*) FILTER(WHERE json_extract(body,'$.state')='open') FROM colony_knowledge WHERE json_extract(body,'$.source_run')=?",
        [run],
        |row| Ok(serde_json::json!({"items":row.get::<_,i64>(0)?,"known":row.get::<_,i64>(1)?,"review":row.get::<_,i64>(2)?,"open":row.get::<_,i64>(3)?})),
    )?)
}

pub fn live_workshop_facts(tx: &Transaction<'_>, since: i64) -> PResult<Vec<(String, String)>> {
    let enabled: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_temp_master WHERE name='workshop_knowledge')
            AND EXISTS(SELECT 1 FROM sqlite_master WHERE name='workshop_membership')",
        [],
        |row| row.get(0),
    )?;
    if !enabled {
        return Ok(Vec::new());
    }
    let mut statement = tx.prepare(
        "SELECT k.topic,k.body FROM workshop_knowledge k
         JOIN workshop_membership m ON m.id=1 AND json_extract(m.body,'$.workshop')=k.workshop
         WHERE k.topic!='*' AND k.seen>? AND EXISTS(
             SELECT 1 FROM json_each(m.body,'$.peers') p, json_each(p.value,'$.projects') grant_item
             WHERE json_extract(p.value,'$.id')=k.peer
               AND grant_item.value=k.topic COLLATE NOCASE)
         ORDER BY length(k.body),k.topic,k.aspect,k.peer",
    )?;
    statement
        .query_map([since], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(Into::into)
}

pub fn learning_requests(tx: &Transaction<'_>, run: &str) -> PResult<Vec<String>> {
    let mut statement = tx.prepare(
        "SELECT i.text FROM task_inputs i JOIN board_members b ON b.root_id=i.root_id
         JOIN run_input_cursors c ON c.run_id=b.run_id
         WHERE b.run_id=? AND (i.run_id IS NULL OR i.run_id=b.run_id) AND i.seq<=c.seq
         ORDER BY i.seq DESC LIMIT 4",
    )?;
    statement
        .query_map([run], |row| row.get(0))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(Into::into)
}

#[allow(clippy::too_many_arguments)]
pub fn save_private_memory(
    tx: &Transaction<'_>,
    id: &str,
    kind: &str,
    scope: &str,
    name: &str,
    text: &str,
    source_run: &str,
    evidence: &str,
    observed_at: i64,
    expires_at: i64,
) -> PResult<usize> {
    Ok(tx.execute(
        "INSERT INTO learned_memory(id,kind,scope,name,text,source_run,evidence,observed_at,expires_at)
         VALUES(?,?,?,?,?,?,?,?,?) ON CONFLICT(id) DO UPDATE SET
         text=excluded.text,source_run=excluded.source_run,evidence=excluded.evidence,
         observed_at=excluded.observed_at,expires_at=excluded.expires_at,revision=revision+1,
         confirmations=CASE WHEN text=excluded.text THEN confirmations+1 ELSE 1 END
         WHERE corrected=0 AND text IS NOT NULL AND source_run IS NOT excluded.source_run AND observed_at<excluded.observed_at",
        params![id, kind, scope, name, text, source_run, evidence, observed_at, expires_at],
    )?)
}

pub struct PrivateMemoryWrite {
    pub id: String,
    pub kind: String,
    pub scope: String,
    pub name: String,
    pub text: String,
    pub source_run: String,
    pub evidence: String,
    pub observed_at: i64,
    pub expires_at: i64,
}

impl crate::Database {
    pub fn save_private_memories(&self, rows: &[PrivateMemoryWrite], at: i64) -> PResult<usize> {
        self.immediate_transaction(|tx| {
            let mut saved = 0;
            for row in rows {
                saved += save_private_memory(
                    tx,
                    &row.id,
                    &row.kind,
                    &row.scope,
                    &row.name,
                    &row.text,
                    &row.source_run,
                    &row.evidence,
                    row.observed_at,
                    row.expires_at,
                )?;
            }
            prune_private_memory(tx, at)?;
            Ok(saved)
        })
    }
}

pub fn prune_private_memory(tx: &Transaction<'_>, at: i64) -> PResult<()> {
    tx.execute(
        "DELETE FROM learned_memory WHERE corrected=0 AND text IS NOT NULL AND
         (expires_at<=? OR id IN (SELECT id FROM learned_memory WHERE corrected=0 AND text IS NOT NULL
         ORDER BY observed_at DESC,id LIMIT -1 OFFSET 256))",
        [at],
    )?;
    Ok(())
}

pub struct PrivateMemoryRecord {
    pub kind: String,
    pub scope: String,
    pub name: String,
    pub text: String,
    pub source_run: String,
    pub evidence: String,
    pub observed_at: i64,
    pub corrected: bool,
    pub confirmations: i64,
}

pub fn private_memory(tx: &Transaction<'_>, at: i64) -> PResult<Vec<PrivateMemoryRecord>> {
    let mut statement = tx.prepare(
        "SELECT kind,scope,name,text,coalesce(source_run,'workshop'),coalesce(evidence,'workshop'),observed_at,corrected,confirmations
         FROM learned_memory WHERE text IS NOT NULL AND (expires_at IS NULL OR expires_at>?)
         ORDER BY corrected DESC,(scope!='*') DESC,observed_at DESC,id",
    )?;
    statement
        .query_map([at], |row| {
            Ok(PrivateMemoryRecord {
                kind: row.get(0)?,
                scope: row.get(1)?,
                name: row.get(2)?,
                text: row.get(3)?,
                source_run: row.get(4)?,
                evidence: row.get(5)?,
                observed_at: row.get(6)?,
                corrected: row.get(7)?,
                confirmations: row.get(8)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()
        .map_err(Into::into)
}
