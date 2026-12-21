//! SQL operations for Run queue state and read models.

use crate::PResult;
use rusqlite::{OptionalExtension as _, Transaction, params};
use serde_json::Value;

pub type ClaimCandidate = (
    String,
    String,
    Option<String>,
    String,
    String,
    u32,
    String,
    Option<String>,
    bool,
);

pub fn run_state_instance_tx(
    tx: &Transaction<'_>,
    run: &str,
) -> PResult<Option<(String, String)>> {
    Ok(tx
        .query_row("SELECT state,instance_id FROM runs WHERE id=?", [run], |row| {
            Ok((row.get(0)?, row.get(1)?))
        })
        .optional()?)
}

pub fn cancel_requested_tx(tx: &Transaction<'_>, run: &str) -> PResult<bool> {
    Ok(tx.query_row(
        "SELECT cancel_requested FROM runs WHERE id=?",
        [run],
        |row| row.get(0),
    )?)
}

pub fn run_json_tx(tx: &Transaction<'_>, run: &str) -> PResult<Option<String>> {
    Ok(tx
        .query_row(
            "SELECT json_object('id',id,'instance_id',instance_id,'state',state,'input',input,
                'report',json(report),'created_at',created_at,'started_at',started_at,
                'finished_at',finished_at) FROM runs WHERE id=?",
            [run],
            |row| row.get(0),
        )
        .optional()?)
}

pub fn remote_dispatch_generation_tx(tx: &Transaction<'_>, run: &str) -> PResult<Option<i64>> {
    Ok(tx
        .query_row(
            "SELECT generation FROM remote_run_dispatches WHERE run_id=?",
            [run],
            |row| row.get(0),
        )
        .optional()?)
}

pub fn clear_run_waits_tx(tx: &Transaction<'_>, run: &str) -> PResult<()> {
    tx.execute("DELETE FROM run_waits WHERE run_id=?", [run])?;
    tx.execute("DELETE FROM run_pauses WHERE run_id=?", [run])?;
    Ok(())
}

pub fn set_run_cancelled_tx(tx: &Transaction<'_>, run: &str) -> PResult<()> {
    tx.execute("UPDATE runs SET cancel_requested=1 WHERE id=?", [run])?;
    Ok(())
}

pub fn set_run_finished_tx(
    tx: &Transaction<'_>,
    run: &str,
    state: &str,
    report: &Value,
    at: i64,
) -> PResult<()> {
    tx.execute(
        "UPDATE runs SET state=?,report=?,finished_at=? WHERE id=?",
        params![state, report.to_string(), at, run],
    )?;
    Ok(())
}

pub fn expire_questions_tx(tx: &Transaction<'_>, expires_at: i64) -> PResult<()> {
    tx.execute(
        "UPDATE runs SET report=json_set(report,'$.question.expires_at',?1)
         WHERE state='waiting' AND json_extract(report,'$.question.id') IS NOT NULL
           AND json_extract(report,'$.question.expires_at') IS NULL",
        [expires_at],
    )?;
    Ok(())
}

pub fn running_runs_tx(tx: &Transaction<'_>) -> PResult<Vec<(String, String, u32)>> {
    let mut statement = tx.prepare(
        "SELECT r.id,r.instance_id,coalesce(w.resume_count,0)
         FROM runs r LEFT JOIN run_waits w ON w.run_id=r.id WHERE r.state='running'",
    )?;
    Ok(statement
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?
        .collect::<Result<Vec<_>, _>>()?)
}

pub fn session_body_tx(tx: &Transaction<'_>, agent: &str) -> PResult<Option<String>> {
    Ok(tx
        .query_row("SELECT body FROM sessions WHERE id=?", [agent], |row| row.get(0))
        .optional()?)
}

pub fn cancel_allowed_tx(tx: &Transaction<'_>, run: &str) -> PResult<bool> {
    Ok(tx.query_row(
        "SELECT cancel_requested=0 FROM runs WHERE id=?",
        [run],
        |row| row.get(0),
    )?)
}

pub fn bump_resume_tx(tx: &Transaction<'_>, run: &str) -> PResult<()> {
    tx.execute("UPDATE run_waits SET resume_count=resume_count+1 WHERE run_id=?", [run])?;
    Ok(())
}

pub fn queue_run_tx(tx: &Transaction<'_>, run: &str) -> PResult<()> {
    tx.execute("UPDATE runs SET state='queued' WHERE id=?", [run])?;
    Ok(())
}

pub fn reopen_input_cursor_tx(tx: &Transaction<'_>, run: &str) -> PResult<()> {
    tx.execute("UPDATE run_input_cursors SET closed=0 WHERE run_id=?", [run])?;
    Ok(())
}

pub fn run_state_tx(tx: &Transaction<'_>, run: &str) -> PResult<String> {
    Ok(tx.query_row("SELECT state FROM runs WHERE id=?", [run], |row| row.get(0))?)
}

pub fn question_answered_tx(tx: &Transaction<'_>, id: &str) -> PResult<bool> {
    Ok(tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM task_inputs WHERE question_id=?)",
        [id],
        |row| row.get(0),
    )?)
}

pub fn set_running_tx(tx: &Transaction<'_>, run: &str, at: i64) -> PResult<()> {
    tx.execute(
        "UPDATE runs SET state='running',started_at=coalesce(started_at,?) WHERE id=?",
        params![at, run],
    )?;
    Ok(())
}

pub fn mark_running_tx(tx: &Transaction<'_>, run: &str) -> PResult<()> {
    tx.execute("UPDATE runs SET state='running' WHERE id=?", [run])?;
    Ok(())
}

pub fn resume_wait_tx(tx: &Transaction<'_>, run: &str, resume_count: u32) -> PResult<()> {
    tx.execute(
        "UPDATE run_waits SET resume_count=?,wake_at=NULL WHERE run_id=?",
        params![resume_count, run],
    )?;
    tx.execute("DELETE FROM run_pauses WHERE run_id=?", [run])?;
    Ok(())
}

pub fn self_selected_task_tx(tx: &Transaction<'_>, run: &str) -> PResult<Option<String>> {
    Ok(tx
        .query_row(
            "SELECT t.id FROM board_tasks t JOIN board_members m ON m.task_id=t.id
             WHERE m.run_id=? AND t.run_id=m.run_id AND t.route_state='self-selected'",
            [run],
            |row| row.get(0),
        )
        .optional()?)
}

pub fn run_finish_context_tx(
    tx: &Transaction<'_>,
    run: &str,
    agent: &str,
) -> PResult<Option<(bool, bool, Option<String>)>> {
    Ok(tx
        .query_row(
            "SELECT r.cancel_requested,coalesce(w.resume_count,0)>0,r.report
             FROM runs r LEFT JOIN run_waits w ON w.run_id=r.id
             WHERE r.id=? AND r.instance_id=? AND r.state='running'",
            params![run, agent],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()?)
}

pub fn paused_tx(tx: &Transaction<'_>, run: &str) -> PResult<bool> {
    Ok(tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM run_pauses WHERE run_id=?)",
        [run],
        |row| row.get(0),
    )?)
}

pub fn resume_count_tx(tx: &Transaction<'_>, run: &str) -> PResult<u32> {
    Ok(tx.query_row(
        "SELECT coalesce((SELECT resume_count FROM run_waits WHERE run_id=?),0)",
        [run],
        |row| row.get(0),
    )?)
}

pub fn ensure_wait_tx(tx: &Transaction<'_>, run: &str, wake_at: Option<i64>) -> PResult<()> {
    match wake_at {
        Some(at) => tx.execute(
            "INSERT INTO run_waits(run_id,wake_at) VALUES(?,?)
             ON CONFLICT(run_id) DO UPDATE SET wake_at=excluded.wake_at",
            params![run, at],
        )?,
        None => tx.execute(
            "INSERT INTO run_waits(run_id,wake_at) VALUES(?,NULL)
             ON CONFLICT(run_id) DO UPDATE SET wake_at=NULL",
            [run],
        )?,
    };
    Ok(())
}

pub fn close_cursor_tx(tx: &Transaction<'_>, run: &str) -> PResult<()> {
    tx.execute("UPDATE run_input_cursors SET closed=0 WHERE run_id=?", [run])?;
    Ok(())
}

pub fn set_waiting_report_tx(tx: &Transaction<'_>, run: &str, report: &Value) -> PResult<()> {
    tx.execute(
        "UPDATE runs SET state='waiting',report=? WHERE id=?",
        params![report.to_string(), run],
    )?;
    Ok(())
}

pub fn clear_expired_leases_tx(tx: &Transaction<'_>) -> PResult<()> {
    tx.execute("UPDATE run_leases SET expires_at=NULL WHERE expires_at IS NOT NULL", [])?;
    Ok(())
}

pub fn finish_context_tx(
    tx: &Transaction<'_>,
    run: &str,
    agent: &str,
) -> PResult<Option<(bool, bool, Option<String>)>> {
    run_finish_context_tx(tx, run, agent)
}

pub fn set_waiting_tx(
    tx: &Transaction<'_>,
    run: &str,
    report: &Value,
    wake_at: Option<i64>,
) -> PResult<()> {
    ensure_wait_tx(tx, run, wake_at)?;
    reopen_input_cursor_tx(tx, run)?;
    set_waiting_report_tx(tx, run, report)
}

pub fn settle_cleanup_tx(
    tx: &Transaction<'_>,
    run: &str,
    agent: &str,
    state: &str,
    report: &Value,
    at: i64,
) -> PResult<()> {
    tx.execute("DELETE FROM run_waits WHERE run_id=?", [run])?;
    tx.execute("DELETE FROM run_pauses WHERE run_id=?", [run])?;
    set_run_finished_tx(tx, run, state, report, at)?;
    tx.execute(
        "UPDATE instances SET state='ready',snapshot=coalesce(
            (SELECT snapshot FROM fleets WHERE id=instances.fleet_id AND wandering=1),snapshot)
         WHERE id=? AND state='busy'",
        [agent],
    )?;
    tx.execute("DELETE FROM board_probes WHERE offered_by=?", [run])?;
    Ok(())
}

pub fn dispatch_generation_tx(tx: &Transaction<'_>, run: &str) -> PResult<Option<i64>> {
    Ok(tx.query_row(
        "SELECT generation FROM remote_run_dispatches WHERE run_id=?", [run], |row| row.get(0),
    ).optional()?)
}

pub fn checkpoint_receipts_tx(tx: &Transaction<'_>, run: &str) -> PResult<Vec<String>> {
    let mut statement = tx.prepare(
        "SELECT json_object('tool',substr(scope,7,instr(substr(scope,7),':')-1),
            'command_key',key,'arguments',json(fingerprint),
            'status',json_extract(response,'$.status'),'revision',json_extract(response,'$.revision'))
         FROM commands WHERE scope IN ('board:progress:'||?1,'board:trace:'||?1,'board:note:'||?1)
           AND key!='remote-started' ORDER BY rowid DESC LIMIT 33",
    )?;
    Ok(statement.query_map([run], |row| row.get(0))?.collect::<Result<Vec<_>, _>>()?)
}

pub fn published_artifacts_for_run_tx(
    tx: &Transaction<'_>, run: &str,
) -> PResult<Vec<(String, String, String, i64)>> {
    let mut statement = tx.prepare(
        "SELECT id,name,digest,bytes FROM workspace_artifacts
         WHERE run_id=? ORDER BY created_at DESC LIMIT 16",
    )?;
    Ok(statement.query_map([run], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)))?
        .collect::<Result<Vec<_>, _>>()?)
}

pub fn report_tx(tx: &Transaction<'_>, run: &str) -> PResult<Option<String>> {
    Ok(tx.query_row("SELECT report FROM runs WHERE id=?", [run], |row| row.get(0)).optional()?)
}

pub fn expired_evidence_run_tx(
    tx: &Transaction<'_>,
    at: i64,
) -> PResult<Option<(String, String, String)>> {
    Ok(tx.query_row(
        "SELECT r.id,r.instance_id,m.task_id FROM runs r JOIN board_members m ON m.run_id=r.id
         JOIN board_evidence_sources e ON e.task_id=m.task_id LEFT JOIN run_leases l ON l.run_id=r.id
         WHERE r.state='queued' AND r.cancel_requested=0
           AND (r.created_at<=? OR l.generation>=3) LIMIT 1",
        [at - 180_000],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
    ).optional()?)
}

pub fn claim_candidate_tx(
    tx: &Transaction<'_>,
    at: i64,
    remote: bool,
    replacement: Option<&str>,
    workspace: bool,
) -> PResult<Option<ClaimCandidate>> {
    Ok(tx.query_row(
        "SELECT r.id,r.instance_id,m.task_id,r.input,i.snapshot,coalesce(w.resume_count,0),
                r.state,json_extract(r.report,'$.question.id'),
                coalesce(json_extract(r.report,'$.operator_paused'),0)
         FROM runs r JOIN instances i ON i.id=r.instance_id
         LEFT JOIN run_waits w ON w.run_id=r.id LEFT JOIN board_members m ON m.run_id=r.id
         LEFT JOIN board_tasks t ON t.id=m.task_id LEFT JOIN board_evidence_sources src ON src.task_id=t.id
         LEFT JOIN board_required_tools req ON req.task_id=t.id
         LEFT JOIN board_portable_tasks portable ON portable.task_id=t.id
              AND (NOT ?2 OR req.task_id IS NULL OR ?4)
              AND (t.state='pending' OR (t.state='running' AND t.run_id=r.id))
              AND r.state='queued' AND r.cancel_requested=0 AND w.run_id IS NULL
              AND (NOT EXISTS(SELECT 1 FROM remote_run_dispatches d WHERE d.run_id=r.id)
                   OR (?3 IS NOT NULL AND EXISTS(SELECT 1 FROM run_leases l WHERE l.run_id=r.id
                       AND (l.worker_id<>?3 OR src.worker_id=?3) AND l.generation<3
                       AND l.expires_at IS NULL)))
              AND NOT EXISTS(SELECT 1 FROM board_task_attachments a WHERE a.task_id=t.root_id)
              AND NOT EXISTS(SELECT 1 FROM board_tasks child WHERE child.parent_id=t.id)
         WHERE (r.state='queued' OR (r.state='waiting' AND r.cancel_requested=0
                AND coalesce(w.wake_at,json_extract(r.report,'$.question.expires_at'))<=?1))
           AND (src.worker_id IS NULL OR (src.worker_id=?3 AND portable.task_id IS NOT NULL
                AND r.created_at>?1-180000
                AND NOT EXISTS(SELECT 1 FROM run_leases l WHERE l.run_id=r.id AND l.generation>=3)))
           AND CASE WHEN ?2 THEN portable.task_id IS NOT NULL ELSE portable.task_id IS NULL
             OR NOT EXISTS(SELECT 1 FROM remote_worker_polls
                WHERE available_until>?1 AND (req.task_id IS NULL OR worker_id LIKE 'workspace:%')) END
         ORDER BY CASE r.state WHEN 'waiting' THEN w.wake_at ELSE r.created_at END,r.rowid LIMIT 1",
        params![at, remote, replacement, workspace],
        |row| Ok((
            row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?,
            row.get(5)?, row.get(6)?, row.get(7)?, row.get(8)?,
        )),
    ).optional()?)
}
