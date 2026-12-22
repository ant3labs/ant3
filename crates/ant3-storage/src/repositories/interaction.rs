//! Storage-owned approval and run-control operations.
use crate::PResult;
use rusqlite::{OptionalExtension, Transaction, params};

pub fn scoped_approval(tx: &Transaction<'_>, run: &str) -> PResult<Option<(String, bool)>> {
    Ok(tx
        .query_row(
            "SELECT m.root_id, EXISTS(SELECT 1 FROM task_approval_context WHERE root_id=m.root_id AND task_scope=1)
             FROM runs r JOIN board_members m ON m.run_id=r.id JOIN board_tasks t ON t.id=m.root_id
             WHERE r.id=? AND m.claimed_task_id IS NOT NULL AND r.state='running' AND r.cancel_requested=0
               AND t.state IN ('pending','running','waiting') AND NOT EXISTS(SELECT 1 FROM run_pauses WHERE run_id=r.id)",
            [run],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?)
}

pub fn direct_approval_available(tx: &Transaction<'_>, run: &str) -> PResult<bool> {
    Ok(tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM runs WHERE id=? AND state='running' AND cancel_requested=0
             AND NOT EXISTS(SELECT 1 FROM run_pauses WHERE run_id=?))
         AND NOT EXISTS(SELECT 1 FROM board_members WHERE run_id=?)",
        params![run, run, run],
        |row| row.get(0),
    )?)
}

pub fn insert_approval(
    tx: &Transaction<'_>,
    id: &str,
    run: &str,
    prompt: &str,
    expires_at: i64,
    granted: bool,
) -> PResult<()> {
    tx.execute(
        "INSERT INTO run_approvals(id,run_id,prompt,expires_at,decision) VALUES(?,?,?,?,?)",
        params![id, run, prompt, expires_at, granted.then_some(true)],
    )?;
    Ok(())
}

pub fn insert_approval_context(
    tx: &Transaction<'_>,
    id: &str,
    root: &str,
    mode: &str,
) -> PResult<()> {
    tx.execute(
        "INSERT INTO task_approval_context(approval_id,root_id,mode) VALUES(?,?,json_extract(?,'$'))",
        params![id, root, mode],
    )?;
    Ok(())
}

pub fn approval_decision(tx: &Transaction<'_>, run: &str, id: &str, at: i64) -> PResult<Option<bool>> {
    Ok(tx
        .query_row(
            "SELECT CASE WHEN a.expires_at<=?3 OR r.state!='running' OR r.cancel_requested OR EXISTS(SELECT 1 FROM run_pauses p WHERE p.run_id=r.id) THEN 0 ELSE a.decision END FROM run_approvals a JOIN runs r ON r.id=a.run_id WHERE a.run_id=?1 AND a.id=?2",
            params![run, id, at],
            |row| row.get(0),
        )
        .optional()?)
}

pub fn close_approval(tx: &Transaction<'_>, run: &str, id: &str) -> PResult<bool> {
    Ok(tx.execute(
        "UPDATE run_approvals SET decision=0 WHERE run_id=? AND id=? AND decision IS NULL",
        params![run, id],
    )? == 1)
}

pub type ApprovalRecord = (String, Option<String>, Option<bool>, bool);

pub fn approval_record(
    tx: &Transaction<'_>,
    id: &str,
    root: &str,
) -> PResult<Option<ApprovalRecord>> {
    Ok(tx
        .query_row(
            "SELECT a.run_id,a.command_key,a.decision,COALESCE(c.task_scope,0)
             FROM run_approvals a JOIN board_members m ON m.run_id=a.run_id
             LEFT JOIN task_approval_context c ON c.approval_id=a.id WHERE a.id=? AND m.root_id=?",
            params![id, root],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .optional()?)
}

pub fn apply_approval(
    tx: &Transaction<'_>,
    id: &str,
    allow: bool,
    key: &str,
    at: i64,
) -> PResult<bool> {
    Ok(tx.execute(
        "UPDATE run_approvals SET decision=?,command_key=? WHERE id=? AND decision IS NULL AND expires_at>? AND EXISTS(SELECT 1 FROM runs r WHERE r.id=run_approvals.run_id AND r.state='running' AND r.cancel_requested=0 AND NOT EXISTS(SELECT 1 FROM run_pauses p WHERE p.run_id=r.id))",
        params![allow, key, id, at],
    )? == 1)
}

pub fn allow_task_approvals(tx: &Transaction<'_>, id: &str, root: &str, at: i64) -> PResult<(bool, Vec<(String, String)>)> {
    let changed = tx.execute(
        "UPDATE task_approval_context SET task_scope=1 WHERE approval_id=? AND root_id=?
         AND EXISTS(SELECT 1 FROM board_tasks WHERE id=? AND state IN ('pending','running','waiting'))",
        params![id, root, root],
    )?;
    if changed != 1 { return Ok((false, Vec::new())) }
    let mut statement = tx.prepare(
        "UPDATE run_approvals SET decision=1 WHERE decision IS NULL AND expires_at>?
         AND run_id IN (SELECT r.id FROM runs r JOIN board_members m ON m.run_id=r.id
             WHERE m.root_id=? AND r.state='running' AND r.cancel_requested=0
               AND NOT EXISTS(SELECT 1 FROM run_pauses WHERE run_id=r.id))
         RETURNING id,run_id",
    )?;
    let rows = statement
        .query_map(params![at, root], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<Result<Vec<(String, String)>, rusqlite::Error>>()?;
    Ok((true, rows))
}

pub fn direct_approval_record(
    tx: &Transaction<'_>,
    run: &str,
    id: &str,
) -> PResult<Option<(Option<String>, Option<bool>)>> {
    Ok(tx
        .query_row(
            "SELECT command_key,decision FROM run_approvals WHERE run_id=? AND id=? AND NOT EXISTS(SELECT 1 FROM board_members WHERE run_id=?)",
            params![run, id, run],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?)
}

pub fn apply_direct_approval(
    tx: &Transaction<'_>,
    run: &str,
    id: &str,
    allow: bool,
    key: &str,
    at: i64,
) -> PResult<bool> {
    Ok(tx.execute(
        "UPDATE run_approvals SET decision=?,command_key=?
         WHERE run_id=? AND id=? AND decision IS NULL AND expires_at>?
           AND EXISTS(SELECT 1 FROM runs WHERE id=? AND state='running' AND cancel_requested=0)
           AND NOT EXISTS(SELECT 1 FROM board_members WHERE run_id=?)",
        params![allow, key, run, id, at, run, run],
    )? == 1)
}

pub fn run_should_stop(tx: &Transaction<'_>, run: &str) -> PResult<bool> {
    Ok(tx.query_row(
        "SELECT state!='running' OR cancel_requested OR EXISTS(SELECT 1 FROM run_pauses p WHERE p.run_id=runs.id) FROM runs WHERE id=?",
        [run],
        |row| row.get(0),
    )?)
}
