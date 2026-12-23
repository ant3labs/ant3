//! Storage-owned workspace change history.
use crate::{PResult, error::fault};
use rusqlite::{OptionalExtension, Transaction, params};
use serde_json::{Value, json};

pub fn run_task(tx: &Transaction<'_>, run: &str) -> PResult<String> {
    Ok(tx.query_row(
        "SELECT coalesce(b.claimed_task_id,b.task_id,'') FROM runs r LEFT JOIN board_members b ON r.instance_id=b.instance_id WHERE r.id=?",
        [run], |row| row.get(0),
    )?)
}

#[allow(clippy::too_many_arguments)]
pub fn record(
    tx: &Transaction<'_>,
    path: &str,
    task: &str,
    run: &str,
    previous: Option<&str>,
    digest: Option<&str>,
    at: i64,
    before: Option<&[u8]>,
) -> PResult<()> {
    if let Some(bytes) = before {
        tx.execute(
            "INSERT OR IGNORE INTO workspace_versions VALUES(?,?)",
            params![previous, bytes],
        )?;
    }
    tx.execute(
        "INSERT INTO workspace_changes(path,task_id,run_id,previous_digest,digest,created_at) VALUES(?,?,?,?,?,?)",
        params![path, task, run, previous, digest, at],
    )?;
    Ok(())
}

pub fn changes(
    tx: &Transaction<'_>,
    task: Option<&str>,
    path: Option<&str>,
    before: i64,
) -> PResult<Value> {
    let mut statement = tx.prepare(
        "SELECT json_object('seq',seq,'path',path,'task_id',nullif(task_id,''),'run_id',run_id,
         'previous_digest',previous_digest,'digest',digest,'created_at',created_at)
         FROM workspace_changes WHERE (?1 IS NULL OR task_id=?1) AND (?2 IS NULL OR path=?2)
         AND seq<?3 ORDER BY seq DESC LIMIT 201",
    )?;
    let mut rows = statement
        .query_map(params![task, path, before], |row| row.get::<_, String>(0))?
        .map(|row| Ok(serde_json::from_str::<Value>(&row?)?))
        .collect::<PResult<Vec<_>>>()?;
    let next = (rows.len() > 200).then(|| rows[199]["seq"].clone());
    rows.truncate(200);
    Ok(json!({"changes":rows,"next_before":next}))
}

pub fn previous_bytes(tx: &Transaction<'_>, seq: i64) -> PResult<(String, Vec<u8>)> {
    tx.query_row(
        "SELECT v.digest,v.content FROM workspace_changes c JOIN workspace_versions v ON c.previous_digest=v.digest WHERE c.seq=?",
        [seq], |row| Ok((row.get(0)?, row.get(1)?)),
    ).optional()?.ok_or_else(|| fault(404, "workspace_version_not_found"))
}

impl crate::Database {
    pub fn record_workspace_change(
        &self,
        path: &str,
        run: &str,
        previous: Option<&str>,
        digest: Option<&str>,
        at: i64,
        before: Option<&[u8]>,
    ) -> PResult<()> {
        self.immediate_transaction(|tx| {
            let task = run_task(tx, run)?;
            record(tx, path, &task, run, previous, digest, at, before)
        })
    }

    pub fn workspace_changes(
        &self,
        task: Option<&str>,
        path: Option<&str>,
        before: i64,
    ) -> PResult<Value> {
        let connection = self.lock()?;
        let mut statement = connection.prepare(
            "SELECT json_object('seq',seq,'path',path,'task_id',nullif(task_id,''),'run_id',run_id,
             'previous_digest',previous_digest,'digest',digest,'created_at',created_at)
             FROM workspace_changes WHERE (?1 IS NULL OR task_id=?1) AND (?2 IS NULL OR path=?2)
             AND seq<?3 ORDER BY seq DESC LIMIT 201",
        )?;
        let mut rows = statement
            .query_map(params![task, path, before], |row| row.get::<_, String>(0))?
            .map(|row| Ok(serde_json::from_str::<Value>(&row?)?))
            .collect::<PResult<Vec<_>>>()?;
        let next = (rows.len() > 200).then(|| rows[199]["seq"].clone());
        rows.truncate(200);
        Ok(json!({"changes":rows,"next_before":next}))
    }

    pub fn workspace_previous_bytes(&self, seq: i64) -> PResult<(String, Vec<u8>)> {
        let connection = self.lock()?;
        connection
            .query_row(
                "SELECT v.digest,v.content FROM workspace_changes c JOIN workspace_versions v ON c.previous_digest=v.digest WHERE c.seq=?",
                [seq],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?
            .ok_or_else(|| fault(404, "workspace_version_not_found"))
    }
}
