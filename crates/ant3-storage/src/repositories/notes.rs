//! SQL operations for the board notes blackboard.

use crate::PResult;
use rusqlite::{OptionalExtension as _, Transaction, params};
use serde_json::Value;

pub fn active_note_tx(tx: &Transaction<'_>, root: &str, key: &str) -> PResult<Option<Value>> {
    let body: Option<String> = tx
        .query_row(
            "SELECT json_object('key',key,'revision',revision,'body',body,'status',status,
                'support',json(support),'support_score',support_score,'source_run_id',source_run_id,
                'superseded_by',superseded_by,'created_at',created_at)
             FROM board_notes WHERE root_id=? AND key=? AND status='active'
             ORDER BY revision DESC LIMIT 1",
            params![root, key],
            |row| row.get(0),
        )
        .optional()?;
    Ok(body.map(|value| serde_json::from_str(&value)).transpose()?)
}

#[allow(clippy::too_many_arguments)]
pub fn insert_note_tx(
    tx: &Transaction<'_>,
    root: &str,
    key: &str,
    revision: i64,
    body: &str,
    status: &str,
    support: &str,
    score: f64,
    run: &str,
    superseded_by: Option<i64>,
    at: i64,
) -> PResult<()> {
    tx.execute(
        "INSERT INTO board_notes(root_id,key,revision,body,status,support,support_score,
            source_run_id,superseded_by,created_at) VALUES(?,?,?,?,?,?,?,?,?,?)",
        params![root, key, revision, body, status, support, score, run, superseded_by, at],
    )?;
    Ok(())
}

pub fn note_key_count_tx(tx: &Transaction<'_>, root: &str) -> PResult<usize> {
    Ok(tx.query_row(
        "SELECT count(DISTINCT key) FROM board_notes WHERE root_id=?",
        [root],
        |row| row.get(0),
    )?)
}

pub fn max_revision_tx(tx: &Transaction<'_>, root: &str, key: &str) -> PResult<i64> {
    Ok(tx.query_row(
        "SELECT max(revision) FROM board_notes WHERE root_id=? AND key=?",
        params![root, key],
        |row| row.get(0),
    )?)
}

pub fn supersede_tx(
    tx: &Transaction<'_>,
    root: &str,
    key: &str,
    revision: i64,
    replacement: i64,
) -> PResult<()> {
    tx.execute(
        "UPDATE board_notes SET status='superseded',superseded_by=?
         WHERE root_id=? AND key=? AND revision=?",
        params![replacement, root, key, revision],
    )?;
    Ok(())
}

pub fn task_exists_tx(tx: &Transaction<'_>, root: &str) -> PResult<bool> {
    Ok(tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM board_tasks WHERE id=?)",
        [root],
        |row| row.get(0),
    )?)
}

pub fn list_notes_tx(tx: &Transaction<'_>, root: &str) -> PResult<Vec<Value>> {
    let mut statement = tx.prepare(
        "SELECT json_object('key',key,'revision',revision,'body',body,'status',status,
            'support',json(support),'support_score',support_score,'source_run_id',source_run_id,
            'superseded_by',superseded_by,'created_at',created_at)
         FROM board_notes WHERE root_id=? ORDER BY key,revision DESC LIMIT 256",
    )?;
    let rows = statement
        .query_map([root], |row| row.get::<_, String>(0))?
        .collect::<Result<Vec<_>, _>>()?;
    rows.into_iter()
        .map(|body| serde_json::from_str(&body).map_err(Into::into))
        .collect()
}

impl crate::Database {
    pub fn active_note(&self, root: &str, key: &str) -> PResult<Option<Value>> {
        let connection = self.lock()?;
        let body: Option<String> = connection
            .query_row(
                "SELECT json_object('key',key,'revision',revision,'body',body,'status',status,
                    'support',json(support),'support_score',support_score,'source_run_id',source_run_id,
                    'superseded_by',superseded_by,'created_at',created_at)
                 FROM board_notes WHERE root_id=? AND key=? AND status='active'
                 ORDER BY revision DESC LIMIT 1",
                params![root, key],
                |row| row.get(0),
            )
            .optional()?;
        body.map(|value| serde_json::from_str(&value).map_err(Into::into))
            .transpose()
    }

    pub fn board_notes(&self, root: &str) -> PResult<Vec<Value>> {
        let connection = self.lock()?;
        let exists: bool = connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM board_tasks WHERE id=?)",
            [root],
            |row| row.get(0),
        )?;
        if !exists {
            return Err(crate::fault(404, "board_task_not_found"));
        }
        let mut statement = connection.prepare(
            "SELECT json_object('key',key,'revision',revision,'body',body,'status',status,
                'support',json(support),'support_score',support_score,'source_run_id',source_run_id,
                'superseded_by',superseded_by,'created_at',created_at)
             FROM board_notes WHERE root_id=? ORDER BY key,revision DESC LIMIT 256",
        )?;
        statement
            .query_map([root], |row| row.get::<_, String>(0))?
            .map(|row| serde_json::from_str(&row?).map_err(Into::into))
            .collect()
    }
}
