//! SQL operations for board pheromone traces.

use crate::{PResult, fault};
use rusqlite::{OptionalExtension as _, Transaction, params};
use serde_json::{Value, json};

pub type TraceView = (String, f64, i64, i64, i64);

pub fn current(tx: &Transaction<'_>, root: &str, key: &str) -> PResult<Option<Value>> {
    let row: Option<String> = tx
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
    Ok(row.map(|body| serde_json::from_str(&body)).transpose()?)
}

pub fn state(tx: &Transaction<'_>, root: &str, key: &str) -> PResult<Option<(f64, i64)>> {
    Ok(tx
        .query_row(
            "SELECT strength,updated_at FROM board_traces WHERE root_id=? AND key=?",
            params![root, key],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?)
}

pub fn view(tx: &Transaction<'_>, root: &str, key: &str) -> PResult<Option<TraceView>> {
    Ok(tx
        .query_row(
            "SELECT kind,strength,deposits,created_at,updated_at
             FROM board_traces WHERE root_id=? AND key=?",
            params![root, key],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                ))
            },
        )
        .optional()?)
}

pub fn kind(tx: &Transaction<'_>, root: &str, key: &str) -> PResult<String> {
    Ok(tx.query_row(
        "SELECT kind FROM board_traces WHERE root_id=? AND key=?",
        params![root, key],
        |row| row.get(0),
    )?)
}

pub fn upsert(
    tx: &Transaction<'_>,
    root: &str,
    key: &str,
    kind: &str,
    strength: f64,
    at: i64,
) -> PResult<()> {
    tx.execute(
        "INSERT INTO board_traces(root_id,key,kind,strength,deposits,created_at,updated_at)
         VALUES(?,?,?,?,1,?,?) ON CONFLICT(root_id,key) DO UPDATE SET
            strength=excluded.strength,deposits=deposits+1,updated_at=excluded.updated_at",
        params![root, key, kind, strength, at, at],
    )?;
    Ok(())
}

pub fn exists(tx: &Transaction<'_>, root: &str, key: &str) -> PResult<bool> {
    Ok(tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM board_traces WHERE root_id=? AND key=?)",
        params![root, key],
        |row| row.get(0),
    )?)
}

pub fn count(tx: &Transaction<'_>, root: &str) -> PResult<usize> {
    Ok(tx.query_row(
        "SELECT count(*) FROM board_traces WHERE root_id=?",
        [root],
        |row| row.get(0),
    )?)
}

pub fn list(tx: &Transaction<'_>, root: &str) -> PResult<Vec<Value>> {
    if !tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM board_tasks WHERE id=?)",
        [root],
        |row| row.get::<_, bool>(0),
    )? {
        return Err(fault(404, "board_task_not_found"));
    }
    let mut statement = tx.prepare(
        "SELECT key,kind,strength,deposits,created_at,updated_at
         FROM board_traces WHERE root_id=?",
    )?;
    Ok(statement
        .query_map([root], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, f64>(2)?,
                row.get::<_, i64>(3)?,
                row.get::<_, i64>(4)?,
                row.get::<_, i64>(5)?,
            ))
        })?
        .map(|row| {
            let (key, kind, strength, deposits, created_at, updated_at) = row?;
            Ok::<Value, rusqlite::Error>(json!({"key":key,"kind":kind,"strength":strength,
                "raw_strength":strength,"deposits":deposits,
                "created_at":created_at,"updated_at":updated_at}))
        })
        .collect::<Result<Vec<_>, _>>()?)
}

pub fn reuse_count(tx: &Transaction<'_>, key: &str) -> PResult<i64> {
    Ok(tx.query_row(
        "SELECT count(*) FROM trace_entries WHERE key=? AND reason='reuse'",
        [key],
        |row| row.get(0),
    )?)
}

pub fn agent_keys(tx: &Transaction<'_>, run: &str) -> PResult<Vec<String>> {
    let mut statement = tx.prepare(
        "SELECT DISTINCT key FROM trace_entries WHERE source_run_id=? AND reason='agent'",
    )?;
    Ok(statement
        .query_map([run], |row| row.get(0))?
        .collect::<Result<Vec<_>, _>>()?)
}

impl crate::Database {
    pub fn trace_view(&self, root: &str, key: &str) -> PResult<Option<TraceView>> {
        let connection = self.lock()?;
        Ok(connection
            .query_row(
                "SELECT kind,strength,deposits,created_at,updated_at FROM board_traces WHERE root_id=? AND key=?",
                params![root, key],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?)),
            )
            .optional()?)
    }

    pub fn board_trace_entries(&self, root: &str) -> PResult<Vec<Value>> {
        self.transaction(|tx| list(tx, root))
    }
}
