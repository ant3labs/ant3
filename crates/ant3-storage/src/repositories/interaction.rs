//! Storage-owned approval and run-control operations.
use crate::PResult;
use rusqlite::{OptionalExtension, Transaction, params};
use serde_json::Value;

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

pub fn approval_decision(
    tx: &Transaction<'_>,
    run: &str,
    id: &str,
    at: i64,
) -> PResult<Option<bool>> {
    let decision = tx
        .query_row(
            "SELECT CASE WHEN a.expires_at<=?3 OR r.state!='running' OR r.cancel_requested OR EXISTS(SELECT 1 FROM run_pauses p WHERE p.run_id=r.id) THEN 0 ELSE a.decision END FROM run_approvals a JOIN runs r ON r.id=a.run_id WHERE a.run_id=?1 AND a.id=?2",
            params![run, id, at],
            |row| row.get::<_, Option<bool>>(0),
        )
        .optional()?;
    // A pending approval has a NULL decision. A missing approval cannot grant
    // permission and must not keep the Worker waiting indefinitely.
    Ok(decision.unwrap_or(Some(false)))
}

pub fn close_approval(tx: &Transaction<'_>, run: &str, id: &str) -> PResult<bool> {
    Ok(tx.execute(
        "UPDATE run_approvals SET decision=0 WHERE run_id=? AND id=? AND decision IS NULL",
        params![run, id],
    )? == 1)
}

pub fn pause_run_for_task(tx: &Transaction<'_>, task: &str, run: &str) -> PResult<usize> {
    Ok(tx.execute(
        "INSERT OR IGNORE INTO run_pauses(run_id,reason)
         SELECT r.id,'operator' FROM board_tasks t JOIN runs r ON r.id=t.run_id
         JOIN run_input_cursors c ON c.run_id=r.id
         WHERE (t.id=?1 OR t.root_id=?1) AND r.id=?2 AND r.state='running' AND r.cancel_requested=0 AND c.closed=0",
        params![task, run],
    )?)
}

pub fn resume_run_for_task(tx: &Transaction<'_>, task: &str, run: &str, at: i64) -> PResult<usize> {
    let changed = tx.execute(
        "UPDATE run_waits SET wake_at=?3 WHERE run_id=?2 AND EXISTS(
           SELECT 1 FROM board_tasks t JOIN runs r ON r.id=t.run_id
           WHERE (t.id=?1 OR t.root_id=?1) AND r.id=run_waits.run_id AND r.state='waiting' AND r.cancel_requested=0
             AND ((wake_at IS NULL AND EXISTS(SELECT 1 FROM run_pauses p WHERE p.run_id=r.id AND p.reason IN ('operator','stalled','budget_soft')))
               OR (wake_at>?3 AND json_extract(r.report,'$.wait.reason')='model_recovery')))",
        params![task, run, at],
    )?;
    if changed == 1 {
        mark_manual_model_recovery(tx, run, at)?;
        return Ok(1);
    }
    // If pause was requested while the run is still winding down (state='running'),
    // allow resuming to cancel the pending pause request cleanly.
    let cancelled_pause = tx.execute(
        "DELETE FROM run_pauses WHERE run_id=?2 AND reason IN ('operator','stalled','budget_soft') AND EXISTS(
           SELECT 1 FROM board_tasks t JOIN runs r ON r.id=t.run_id
           WHERE (t.id=?1 OR t.root_id=?1) AND r.id=run_pauses.run_id AND r.state='running' AND r.cancel_requested=0)",
        params![task, run],
    )?;
    Ok(cancelled_pause)
}

fn mark_manual_model_recovery(tx: &Transaction<'_>, run: &str, at: i64) -> PResult<()> {
    tx.execute(
        "UPDATE runs SET report=json_set(report,'$.wait.operator_requested',json('true'),'$.wait.wake_at_ms',?2)
         WHERE id=?1 AND json_extract(report,'$.wait.reason')='model_recovery'",
        params![run, at],
    )?;
    Ok(())
}

fn wake_operator_input_recipients(
    tx: &Transaction<'_>,
    root: &str,
    run: Option<&str>,
    input: i64,
    at: i64,
) -> PResult<()> {
    // A message can arrive while the pause is still stopping the worker.
    // Record both pause and model-recovery wake-ups in the input transaction.
    let mut statement = tx.prepare(
        "INSERT INTO run_waits(run_id,wake_at)
         SELECT r.id,?3 FROM runs r JOIN board_members m ON m.run_id=r.id
         JOIN run_input_cursors c ON c.run_id=r.id
         WHERE m.root_id=?1 AND (?2 IS NULL OR r.id=?2) AND r.state IN ('running','waiting')
           AND r.cancel_requested=0 AND c.closed=0
           AND (EXISTS(SELECT 1 FROM run_pauses p WHERE p.run_id=r.id AND p.reason IN ('operator','stalled','budget_soft'))
             OR (r.state='waiting' AND json_extract(r.report,'$.wait.reason')='model_recovery'))
         ON CONFLICT(run_id) DO UPDATE SET wake_at=excluded.wake_at
           WHERE run_waits.wake_at IS NULL OR run_waits.wake_at>excluded.wake_at
         RETURNING run_id",
    )?;
    let recipients = statement
        .query_map(params![root, run, at], |row| row.get::<_, String>(0))?
        .collect::<Result<Vec<_>, _>>()?;
    for recipient in recipients {
        mark_manual_model_recovery(tx, &recipient, at)?;
        crate::repositories::events::append_tx(
            tx,
            "run.resume_requested",
            &recipient,
            &serde_json::json!({"input_seq":input}),
            at,
        )?;
    }
    Ok(())
}

pub fn close_run_approvals(tx: &Transaction<'_>, run: &str) -> PResult<()> {
    tx.execute(
        "UPDATE run_approvals SET decision=0 WHERE run_id=? AND decision IS NULL",
        [run],
    )?;
    Ok(())
}

pub fn wake_run(tx: &Transaction<'_>, run: &str, at: i64) -> PResult<()> {
    tx.execute(
        "UPDATE run_waits SET wake_at=? WHERE run_id=?",
        params![at, run],
    )?;
    Ok(())
}

pub fn execution_status_rows(tx: &Transaction<'_>, root: &str) -> PResult<Vec<Value>> {
    let mut statement = tx.prepare(
        "SELECT json_object(
          'run_id',r.id,'task_id',m.task_id,'state',r.state,'instance_id',r.instance_id,
          'ant_id',(SELECT ant_id FROM ant_instances WHERE instance_id=r.instance_id),
          'ant_number',(SELECT ant_number FROM ant_instances WHERE instance_id=r.instance_id),
          'queued_followups',(SELECT count(*) FROM run_followups f WHERE f.run_id=r.id AND f.delivered=0),
          'applied_through',(SELECT seq FROM run_input_cursors c WHERE c.run_id=r.id),
          'accepts_input',EXISTS(SELECT 1 FROM run_input_cursors c WHERE c.run_id=r.id AND c.closed=0 AND r.state IN ('queued','running','waiting') AND r.cancel_requested=0),
          'question',json_extract(r.report,'$.question'),'wait',json_extract(r.report,'$.wait'),
          'operator_paused',coalesce(json_extract(r.report,'$.operator_paused'),0),'error',json_extract(r.report,'$.error.code'),
          'task_title',(SELECT title FROM board_tasks WHERE id=m.task_id),
          'last_failure',json((SELECT json_object('tool',json_extract(f.body,'$.data.call.name'),'error',json_extract(f.body,'$.data.receipt.error.code'),'exit_code',json_extract(f.body,'$.data.receipt.exit_code'),'receipt',json_extract(f.body,'$.data.receipt')) FROM events f WHERE f.subject=r.id AND f.kind='execution.tool_completed' AND json_extract(f.body,'$.data.receipt.outcome') IN ('error','cancelled') ORDER BY f.seq DESC LIMIT 1)),
          'receipt_count',(SELECT count(*) FROM events e WHERE e.subject=r.id AND e.kind='execution.tool_completed' AND json_type(e.body,'$.data.receipt')='object'),
          'last_event',json((SELECT json_object('kind',e.kind,'at',e.at,'tool',json_extract(e.body,'$.data.call.name'),'error',json_extract(e.body,'$.data.receipt.error.code'),'exit_code',json_extract(e.body,'$.data.receipt.exit_code'),'receipt',json_extract(e.body,'$.data.receipt'),'elapsed_secs',json_extract(e.body,'$.data.data.elapsed_secs'),'quiet_secs',json_extract(e.body,'$.data.data.quiet_secs'),'output_bytes',json_extract(e.body,'$.data.data.output_bytes'),'answer',json_extract(e.body,'$.data.data.answer')) FROM events e WHERE e.subject=r.id AND e.kind IN ('run.started','run.waiting','run.question','run.input_applied','run.resumed','run.settled','execution.model_started','execution.model_progress','execution.tool_started','execution.tool_progress','execution.tool_completed','execution.command_update') ORDER BY e.seq DESC LIMIT 1)))
         FROM board_members m JOIN runs r ON r.id=m.run_id WHERE m.root_id=? ORDER BY r.created_at DESC,r.rowid DESC LIMIT 64",
    )?;
    statement
        .query_map([root], |row| row.get::<_, String>(0))?
        .map(|row| Ok(serde_json::from_str(&row?)?))
        .collect()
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

pub fn allow_task_approvals(
    tx: &Transaction<'_>,
    id: &str,
    root: &str,
    at: i64,
) -> PResult<(bool, Vec<(String, String)>)> {
    let changed = tx.execute(
        "UPDATE task_approval_context SET task_scope=1 WHERE approval_id=? AND root_id=?
         AND EXISTS(SELECT 1 FROM board_tasks WHERE id=? AND state IN ('pending','running','waiting'))",
        params![id, root, root],
    )?;
    if changed != 1 {
        return Ok((false, Vec::new()));
    }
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

pub fn task_root(tx: &Transaction<'_>, task: &str) -> PResult<Option<String>> {
    Ok(tx
        .query_row(
            "SELECT root_id FROM board_tasks WHERE id=?",
            [task],
            |row| row.get(0),
        )
        .optional()?)
}

pub fn followup_record(
    tx: &Transaction<'_>,
    root: &str,
    key: &str,
) -> PResult<Option<(String, String)>> {
    Ok(tx
        .query_row(
            "SELECT text,run_id FROM run_followups WHERE root_id=? AND command_key=?",
            params![root, key],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?)
}

pub type TaskInputRecord = (i64, String, Option<String>, Option<String>);

pub fn task_input_record(
    tx: &Transaction<'_>,
    root: &str,
    key: &str,
) -> PResult<Option<TaskInputRecord>> {
    Ok(tx
        .query_row(
            "SELECT seq,text,question_id,run_id FROM task_inputs WHERE root_id=? AND command_key=?",
            params![root, key],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .optional()?)
}

pub fn input_command_exists(tx: &Transaction<'_>, root: &str, key: &str) -> PResult<bool> {
    Ok(tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM task_inputs WHERE root_id=?1 AND command_key=?2
             UNION ALL SELECT 1 FROM run_followups WHERE root_id=?1 AND command_key=?2)",
        params![root, key],
        |row| row.get(0),
    )?)
}

pub fn attachment_count(tx: &Transaction<'_>, task: &str) -> PResult<usize> {
    Ok(tx.query_row(
        "SELECT count(*) FROM board_task_attachments WHERE task_id=?",
        [task],
        |row| row.get(0),
    )?)
}

pub fn insert_followup(
    tx: &Transaction<'_>,
    root: &str,
    run: &str,
    key: &str,
    text: &str,
) -> PResult<bool> {
    Ok(tx.execute(
        "INSERT INTO run_followups(root_id,run_id,command_key,text) SELECT m.root_id,r.id,?3,?4 FROM runs r JOIN board_members m ON m.run_id=r.id JOIN run_input_cursors c ON c.run_id=r.id WHERE m.root_id=?1 AND r.id=?2 AND r.state IN ('running','waiting') AND r.cancel_requested=0 AND c.closed=0",
        params![root, run, key, text],
    )? == 1)
}

pub fn question_run(
    tx: &Transaction<'_>,
    root: &str,
    question: &str,
    at: i64,
) -> PResult<Option<String>> {
    Ok(tx
        .query_row(
            "SELECT r.id FROM runs r JOIN board_members m ON m.run_id=r.id
             WHERE m.root_id=? AND r.state='waiting' AND r.cancel_requested=0
               AND json_extract(r.report,'$.question.id')=?
               AND json_extract(r.report,'$.question.expires_at')>?
               AND NOT EXISTS(SELECT 1 FROM task_inputs i WHERE i.question_id=?)",
            params![root, question, at, question],
            |row| row.get(0),
        )
        .optional()?)
}

pub fn active_input_run(tx: &Transaction<'_>, root: &str, run: Option<&str>) -> PResult<bool> {
    Ok(tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM runs r JOIN board_members m ON m.run_id=r.id
         JOIN run_input_cursors c ON c.run_id=r.id
         WHERE m.root_id=? AND (?2 IS NULL OR r.id=?2) AND r.state IN ('queued','running','waiting')
           AND r.cancel_requested=0 AND c.closed=0)",
        params![root, run],
        |row| row.get(0),
    )?)
}

pub fn insert_task_input(
    tx: &Transaction<'_>,
    root: &str,
    run: Option<&str>,
    question: Option<&str>,
    key: &str,
    text: &str,
    at: i64,
) -> PResult<i64> {
    tx.execute(
        "INSERT INTO task_inputs(root_id,run_id,question_id,command_key,text,created_at) VALUES(?,?,?,?,?,?)",
        params![root, run, question, key, text, at],
    )?;
    Ok(tx.last_insert_rowid())
}

pub fn resuming_user_answer(tx: &Transaction<'_>, agent: &str) -> PResult<bool> {
    Ok(tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM runs r JOIN run_waits w ON w.run_id=r.id
         WHERE r.instance_id=? AND r.state='running' AND w.resume_count>0 AND r.cancel_requested=0
           AND json_extract(r.report,'$.question.id') IS NOT NULL)",
        [agent],
        |row| row.get(0),
    )?)
}

pub fn enable_operator_input(tx: &Transaction<'_>, run: &str) -> PResult<()> {
    tx.execute(
        "INSERT OR IGNORE INTO run_input_cursors(run_id,seq)
         VALUES(?1, coalesce((SELECT json_extract(body,'$.previous_input_seq') FROM events
          WHERE subject=(SELECT root_id FROM board_members WHERE run_id=?1)
            AND kind='task.input_received' AND json_extract(body,'$.mode')='continuation'
          ORDER BY seq DESC LIMIT 1),0))",
        [run],
    )?;
    Ok(())
}

pub fn input_cursor(tx: &Transaction<'_>, run: &str) -> PResult<i64> {
    Ok(tx
        .query_row(
            "SELECT seq FROM run_input_cursors WHERE run_id=?",
            [run],
            |row| row.get(0),
        )
        .optional()?
        .unwrap_or(0))
}

pub type OperatorInputRow = (i64, String, Option<String>, Option<String>);

pub struct InputAttachment<'a> {
    pub name: &'a str,
    pub media_type: &'a str,
    pub content: &'a [u8],
}

pub struct TaskInputResult {
    pub response: Value,
    pub task_view: bool,
}

pub struct TaskInputCommand<'a> {
    pub task: &'a str,
    pub text: &'a str,
    pub question_id: Option<&'a str>,
    pub run_id: Option<&'a str>,
    pub key: &'a str,
    pub queued: bool,
    pub fingerprint: &'a str,
    pub attachments: &'a [InputAttachment<'a>],
    pub max_attachments: usize,
    pub max_attachment_bytes: usize,
    pub at: i64,
}

pub struct CheckpointOperatorInput<'a> {
    pub run: &'a str,
    pub agent: &'a str,
    pub revision: u64,
    pub header: &'a serde_json::Value,
    pub events_from: usize,
    pub events: &'a [serde_json::Value],
    pub cursor: i64,
    pub closed: bool,
    pub at: i64,
}

pub fn operator_input_rows(
    tx: &Transaction<'_>,
    run: &str,
    cursor: i64,
) -> PResult<Vec<OperatorInputRow>> {
    let is_workshop: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM workshop_turns WHERE run_id=?)",
        [run],
        |row| row.get(0),
    )?;
    if is_workshop {
        let mut statement = tx.prepare(
            "SELECT seq, text, NULL, NULL FROM workshop_run_inputs
             WHERE run_id=? AND seq>? ORDER BY seq",
        )?;
        return statement
            .query_map(params![run, cursor], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
            })?
            .collect::<Result<Vec<_>, _>>()
            .map_err(Into::into);
    }
    let mut statement = tx.prepare(
        "SELECT i.seq,i.text,i.question_id,c.response FROM task_inputs i
         LEFT JOIN commands c ON c.scope='board:input-files:' || i.root_id AND c.key=i.command_key
         WHERE i.root_id=(SELECT root_id FROM board_members WHERE run_id=?)
           AND (i.run_id IS NULL OR i.run_id=?) AND i.seq>? ORDER BY i.seq",
    )?;
    statement
        .query_map(params![run, run, cursor], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
        })?
        .collect::<Result<Vec<_>, _>>()
        .map_err(Into::into)
}

impl crate::Database {
    /// Apply a board-scoped approval and its task-wide propagation atomically.
    /// Returns true when the command was already applied for the same key.
    pub fn decide_scoped_approval(
        &self,
        task: &str,
        id: &str,
        allow: bool,
        task_scope: bool,
        key: &str,
        at: i64,
    ) -> PResult<bool> {
        self.immediate_transaction(|tx| {
            let view = crate::repositories::board::task_base(tx, task)?
                .ok_or_else(|| crate::fault(404, "board_task_not_found"))?;
            let root = view["root_id"]
                .as_str()
                .ok_or_else(|| crate::fault(500, "board_task_root_missing"))?;
            let row = approval_record(tx, id, root)?
                .ok_or_else(|| crate::fault(409, "question_closed"))?;
            if row.1.as_deref() == Some(key) && row.2 == Some(allow) && row.3 == task_scope {
                return Ok(true);
            }
            if !matches!(view["state"].as_str(), Some("pending" | "running" | "waiting")) {
                return Err(crate::fault(409, "question_closed"));
            }
            if !apply_approval(tx, id, allow, key, at)? {
                return Err(crate::fault(409, "question_closed"));
            }
            let scope = if task_scope { "task" } else { "once" };
            crate::repositories::events::append_tx(
                tx,
                "run.approval_decided",
                &row.0,
                &serde_json::json!({"id":id,"allowed":allow,"scope":scope}),
                at,
            )?;
            if task_scope {
                let (changed, pending) = allow_task_approvals(tx, id, root, at)?;
                if !changed {
                    return Err(crate::fault(409, "question_closed"));
                }
                for (other, run) in pending {
                    crate::repositories::events::append_tx(
                        tx,
                        "run.approval_decided",
                        &run,
                        &serde_json::json!({"id":other,"allowed":true,"scope":scope,"automatic":true}),
                        at,
                    )?;
                }
            }
            Ok(false)
        })
    }

    /// Pause or resume a task run, preserving command replay and event ordering.
    /// Returns true when the command was already applied for the same key.
    pub fn control_task_run(
        &self,
        task: &str,
        run: &str,
        pause: bool,
        key: &str,
        at: i64,
    ) -> PResult<bool> {
        let scope = format!("run-control:{task}");
        let fingerprint = format!("{run}:{pause}");
        self.immediate_transaction(|tx| {
            if crate::repositories::board_transitions::replay(tx, &scope, key, &fingerprint)?
                .is_some()
            {
                return Ok(true);
            }
            let changed = if pause {
                pause_run_for_task(tx, task, run)?
            } else {
                resume_run_for_task(tx, task, run, at)?
            };
            if changed != 1 {
                return Err(crate::fault(409, "run_control_unavailable"));
            }
            if pause {
                close_run_approvals(tx, run)?;
            }
            let kind = if pause {
                "run.pause_requested"
            } else {
                "run.resume_requested"
            };
            crate::repositories::events::append_tx(
                tx,
                kind,
                run,
                &serde_json::json!({"task_id":task}),
                at,
            )?;
            crate::repositories::board_transitions::receipt(
                tx,
                &scope,
                key,
                &fingerprint,
                serde_json::json!({}),
            )?;
            Ok(false)
        })
    }

    pub fn submit_task_input(&self, command: &TaskInputCommand<'_>) -> PResult<TaskInputResult> {
        self.immediate_transaction(|tx| {
            let root = task_root(tx, command.task)?
                .ok_or_else(|| crate::fault(404, "board_task_not_found"))?;
            let scope = format!("input-files:{root}");
            let replayed = crate::repositories::board_transitions::replay(
                tx,
                &scope,
                command.key,
                command.fingerprint,
            )?
            .is_some();
            if command.queued {
                if let Some((previous, target)) = followup_record(tx, &root, command.key)? {
                    if previous != command.text
                        || command.run_id.is_some_and(|run| run != target)
                        || (!command.attachments.is_empty() && !replayed)
                    {
                        return Err(crate::fault(409, "idempotency_conflict"));
                    }
                    return Ok(TaskInputResult {
                        response: Value::Null,
                        task_view: true,
                    });
                }
            } else if let Some((seq, previous, question, run)) =
                task_input_record(tx, &root, command.key)?
            {
                if previous != command.text
                    || question.as_deref() != command.question_id
                    || (question.is_none() && run.as_deref() != command.run_id)
                    || (!command.attachments.is_empty() && !replayed)
                {
                    return Err(crate::fault(409, "idempotency_conflict"));
                }
                return Ok(TaskInputResult {
                    response: serde_json::json!({"seq":seq,"task_id":root,"status":"received"}),
                    task_view: false,
                });
            }
            let mut body = serde_json::json!({"text":command.text});
            if !command.attachments.is_empty() {
                if input_command_exists(tx, &root, command.key)? {
                    return Err(crate::fault(409, "idempotency_conflict"));
                }
                let (count, bytes) = crate::registry::board::attachment_usage(tx, &root)?;
                let added_bytes = command
                    .attachments
                    .iter()
                    .map(|item| item.content.len())
                    .sum::<usize>();
                if count + command.attachments.len() > command.max_attachments
                    || bytes + added_bytes > command.max_attachment_bytes
                {
                    return Err(crate::fault(413, "task_attachments_limit"));
                }
                let records = command
                    .attachments
                    .iter()
                    .map(|item| crate::registry::board::AttachmentRecord {
                        name: item.name,
                        media_type: item.media_type,
                        content: item.content,
                    })
                    .collect::<Vec<_>>();
                crate::registry::board::insert_attachments(tx, &root, count, &records)?;
                body["attachment_start"] = serde_json::json!(count);
                body["attachment_count"] = serde_json::json!(command.attachments.len());
                crate::repositories::board_transitions::receipt(
                    tx,
                    &scope,
                    command.key,
                    command.fingerprint,
                    serde_json::json!([count, count + command.attachments.len()]),
                )?;
            }
            if command.queued {
                let task_view = crate::repositories::board::task_base(tx, command.task)?
                    .ok_or_else(|| crate::fault(404, "board_task_not_found"))?;
                let run = command
                    .run_id
                    .or_else(|| task_view["run_id"].as_str())
                    .ok_or_else(|| crate::fault(409, "task_not_running"))?;
                if !insert_followup(tx, &root, run, command.key, command.text)? {
                    return Err(crate::fault(409, "recipient_not_running"));
                }
                body["mode"] = serde_json::json!("follow_up");
                body["run_id"] = serde_json::json!(run);
                crate::repositories::events::append_tx(
                    tx,
                    "task.input_received",
                    &root,
                    &body,
                    command.at,
                )?;
                return Ok(TaskInputResult {
                    response: Value::Null,
                    task_view: true,
                });
            }
            let run = if let Some(question_id) = command.question_id {
                let run = question_run(tx, &root, question_id, command.at)?
                    .ok_or_else(|| crate::fault(409, "question_closed"))?;
                wake_run(tx, &run, command.at)?;
                Some(run)
            } else {
                let active = active_input_run(tx, &root, command.run_id)?;
                if !active {
                    let code = if command.run_id.is_some() {
                        "recipient_not_running"
                    } else {
                        "task_not_running"
                    };
                    return Err(crate::fault(409, code));
                }
                command.run_id.map(str::to_owned)
            };
            let seq = insert_task_input(
                tx,
                &root,
                run.as_deref(),
                command.question_id,
                command.key,
                command.text,
                command.at,
            )?;
            body["seq"] = serde_json::json!(seq);
            body["question_id"] = serde_json::json!(command.question_id);
            body["run_id"] = serde_json::json!(run);
            crate::repositories::events::append_tx(
                tx,
                "task.input_received",
                &root,
                &body,
                command.at,
            )?;
            if command.question_id.is_none() {
                wake_operator_input_recipients(tx, &root, run.as_deref(), seq, command.at)?;
            }
            Ok(TaskInputResult {
                response: serde_json::json!({"seq":seq,"task_id":root,"status":"received"}),
                task_view: false,
            })
        })
    }

    pub fn request_approval(
        &self,
        id: &str,
        run: &str,
        prompt: &str,
        mode: &str,
        expires_at: i64,
        at: i64,
    ) -> PResult<String> {
        self.immediate_transaction(|tx| {
            let scoped = scoped_approval(tx, run)?;
            let (root, granted) = match scoped {
                Some((root, granted)) => (Some(root), granted),
                None => {
                    if !direct_approval_available(tx, run)? {
                        return Err(crate::fault(409, "approval_unavailable"));
                    }
                    (None, false)
                }
            };
            insert_approval(tx, id, run, prompt, expires_at, granted)?;
            if granted {
                crate::repositories::events::append_tx(
                    tx,
                    "run.approval_decided",
                    run,
                    &serde_json::json!({"id":id,"allowed":true,"scope":"task","automatic":true}),
                    at,
                )?;
            } else {
                let can_allow_task = root.is_some();
                if let Some(root) = root {
                    insert_approval_context(tx, id, &root, mode)?;
                }
                crate::repositories::events::append_tx(
                    tx,
                    "run.question",
                    run,
                    &serde_json::json!({"kind":"approval","id":id,"prompt":prompt,"choices":["允许一次","拒绝"],"approval_mode":serde_json::from_str::<serde_json::Value>(mode)?,"can_allow_task":can_allow_task}),
                    at,
                )?;
            }
            Ok(id.to_owned())
        })
    }

    pub fn close_approval(&self, run: &str, id: &str, at: i64) -> PResult<()> {
        self.immediate_transaction(|tx| {
            if close_approval(tx, run, id)? {
                crate::repositories::events::append_tx(
                    tx,
                    "run.approval_closed",
                    run,
                    &serde_json::json!({"id":id}),
                    at,
                )?;
            }
            Ok(())
        })
    }

    pub fn decide_direct_approval(
        &self,
        run: &str,
        id: &str,
        allow: bool,
        key: &str,
        at: i64,
    ) -> PResult<serde_json::Value> {
        self.immediate_transaction(|tx| {
            let previous = direct_approval_record(tx, run, id)?;
            let Some((command_key, decision)) = previous else {
                return Err(crate::fault(404, "approval_not_found"));
            };
            if command_key.as_deref() == Some(key) && decision == Some(allow) {
                return Ok(serde_json::json!({"run_id":run,"approval_id":id,"allowed":allow}));
            }
            if !apply_direct_approval(tx, run, id, allow, key, at)? {
                return Err(crate::fault(409, "approval_closed"));
            }
            crate::repositories::events::append_tx(
                tx,
                "run.approval_decided",
                run,
                &serde_json::json!({"id":id,"allowed":allow,"scope":"once"}),
                at,
            )?;
            Ok(serde_json::json!({"run_id":run,"approval_id":id,"allowed":allow}))
        })
    }

    pub fn operator_input_snapshot(&self, run: &str) -> PResult<(i64, Vec<OperatorInputRow>)> {
        self.transaction(|tx| {
            let cursor = input_cursor(tx, run)?;
            Ok((cursor, operator_input_rows(tx, run, cursor)?))
        })
    }

    pub fn execution_status_rows(&self, root: &str) -> PResult<Vec<Value>> {
        self.read_transaction(|tx| execution_status_rows(tx, root))
    }

    pub fn checkpoint_operator_input(
        &self,
        command: &CheckpointOperatorInput<'_>,
    ) -> PResult<bool> {
        self.immediate_transaction(|tx| {
            if paused(tx, command.run)? {
                return Err(crate::fault(409, "cancelled"));
            }
            if latest_input(tx, command.run)? != command.cursor {
                return Ok(false);
            }
            let _ = crate::Database::save_session_delta(
                tx,
                command.agent,
                command.revision,
                command.header,
                command.events_from,
                command.events,
            )
            .map_err(|error| crate::fault(409, &error.1))?;
            let mut closed = command.closed;
            if closed && let Some((seq, root, text, key)) = pending_followup(tx, command.run)? {
                let command_key = key.unwrap_or_else(|| uuid::Uuid::new_v4().simple().to_string());
                insert_delivered_input(tx, &root, command.run, &command_key, &text, command.at)?;
                mark_followup_delivered(tx, seq)?;
                closed = false;
            }
            let previous = cursor_value(tx, command.run)?.unwrap_or(0);
            upsert_cursor(tx, command.run, command.cursor, closed)?;
            if command.cursor > previous {
                crate::repositories::events::append_tx(
                    tx,
                    "run.input_applied",
                    command.run,
                    // The lower bound excludes inputs inherited from a previous turn.
                    &serde_json::json!({"after_input":previous,"through_input":command.cursor}),
                    command.at,
                )?;
            }
            Ok(true)
        })
    }

    pub fn approval_decision(&self, run: &str, id: &str, at: i64) -> PResult<Option<bool>> {
        self.read_transaction(|tx| approval_decision(tx, run, id, at))
    }

    pub fn run_should_stop(&self, run: &str) -> PResult<bool> {
        self.read_transaction(|tx| run_should_stop(tx, run))
    }

    pub fn drain_active_runs_for_shutdown(&self, at: i64) -> PResult<usize> {
        self.immediate_transaction(|tx| {
            let runs = {
                let mut statement = tx.prepare(
                    "SELECT r.id FROM runs r
                     WHERE r.state='running' AND r.cancel_requested=0
                       AND NOT EXISTS(SELECT 1 FROM run_pauses p WHERE p.run_id=r.id)",
                )?;
                statement
                    .query_map([], |row| row.get::<_, String>(0))?
                    .collect::<Result<Vec<_>, _>>()?
            };
            for run in &runs {
                tx.execute(
                    "INSERT OR IGNORE INTO run_pauses(run_id,reason) VALUES(?,'shutdown')",
                    [run],
                )?;
                crate::repositories::events::append_tx(
                    tx,
                    "run.shutdown_drain",
                    run,
                    &serde_json::json!({"reason":"daemon_shutdown"}),
                    at,
                )?;
            }
            Ok(runs.len())
        })
    }

    pub fn resuming_user_answer(&self, agent: &str) -> PResult<bool> {
        self.transaction(|tx| resuming_user_answer(tx, agent))
    }

    pub fn enable_operator_input(&self, run: &str) -> PResult<()> {
        self.immediate_transaction(|tx| enable_operator_input(tx, run))
    }
}

pub fn paused(tx: &Transaction<'_>, run: &str) -> PResult<bool> {
    Ok(tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM run_pauses WHERE run_id=?)",
        [run],
        |row| row.get(0),
    )?)
}

pub type PendingFollowup = (i64, String, String, Option<String>);

pub fn pending_followup(tx: &Transaction<'_>, run: &str) -> PResult<Option<PendingFollowup>> {
    Ok(tx
        .query_row(
            "SELECT f.seq,f.root_id,f.text,c.key FROM run_followups f
             LEFT JOIN commands c ON c.scope='board:input-files:' || f.root_id AND c.key=f.command_key
             WHERE f.run_id=? AND f.delivered=0 ORDER BY f.seq LIMIT 1",
            [run],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .optional()?)
}

pub fn insert_delivered_input(
    tx: &Transaction<'_>,
    root: &str,
    run: &str,
    key: &str,
    text: &str,
    at: i64,
) -> PResult<()> {
    tx.execute(
        "INSERT INTO task_inputs(root_id,run_id,command_key,text,created_at) VALUES(?,?,?,?,?)",
        params![root, run, key, text, at],
    )?;
    Ok(())
}

pub fn mark_followup_delivered(tx: &Transaction<'_>, seq: i64) -> PResult<()> {
    tx.execute("UPDATE run_followups SET delivered=1 WHERE seq=?", [seq])?;
    Ok(())
}

pub fn cursor_value(tx: &Transaction<'_>, run: &str) -> PResult<Option<i64>> {
    Ok(tx
        .query_row(
            "SELECT seq FROM run_input_cursors WHERE run_id=?",
            [run],
            |row| row.get(0),
        )
        .optional()?)
}

pub fn upsert_cursor(tx: &Transaction<'_>, run: &str, seq: i64, closed: bool) -> PResult<()> {
    tx.execute(
        "INSERT INTO run_input_cursors(run_id,seq,closed) VALUES(?,?,?)
         ON CONFLICT(run_id) DO UPDATE SET seq=excluded.seq,closed=excluded.closed",
        params![run, seq, closed],
    )?;
    Ok(())
}

pub fn latest_input(tx: &Transaction<'_>, run: &str) -> PResult<i64> {
    let is_workshop: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM workshop_turns WHERE run_id=?)",
        [run],
        |row| row.get(0),
    )?;
    if is_workshop {
        return Ok(tx.query_row(
            "SELECT coalesce(max(seq),0) FROM workshop_run_inputs WHERE run_id=?",
            [run],
            |row| row.get(0),
        )?);
    }
    Ok(tx.query_row(
        "SELECT coalesce(max(seq),0) FROM task_inputs WHERE root_id=(SELECT root_id FROM board_members WHERE run_id=?) AND (run_id IS NULL OR run_id=?)",
        params![run, run],
        |row| row.get(0),
    )?)
}
