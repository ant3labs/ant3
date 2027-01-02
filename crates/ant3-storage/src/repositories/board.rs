//! Board read models used by the scheduler.

use crate::{Database, PResult};
use rusqlite::{OptionalExtension, Transaction, params};
use serde_json::Value;

/// The base task projection belongs to Storage because it is a database read
/// model, not a scheduling decision.
pub fn task_base(tx: &Transaction<'_>, id: &str) -> PResult<Option<Value>> {
    let body: Option<String> = tx
        .query_row(
            "SELECT json_object('id',id,'root_id',root_id,'parent_id',parent_id,'title',title,'instructions',instructions,'acceptance',acceptance,'state',state,'depth',depth,'route_state',route_state,'preset_name',preset_name,'preset_version',preset_version,'route_reason',route_reason,'instance_id',instance_id,'run_id',run_id,'source_run_id',source_run_id,
                      'workshop_origin',json((SELECT json_object('seq',o.turn_seq,'run_id',t.run_id)
                          FROM workshop_task_origins o JOIN workshop_turns t ON t.seq=o.turn_seq
                          WHERE o.task_id=board_tasks.id)),
                      'review_level',(SELECT root.review_level FROM board_tasks root WHERE root.id=board_tasks.root_id),'collaboration',json(CASE WHEN collaboration=1 THEN 'true' ELSE 'false' END),'result',json(result),'error',error,'created_at',created_at,'finished_at',finished_at) FROM board_tasks WHERE id=?",
            [id],
            |row| row.get(0),
        )
        .optional()?;
    body.map(|body| serde_json::from_str(&body).map_err(Into::into))
        .transpose()
}

pub fn task_tools(tx: &Transaction<'_>, id: &str) -> PResult<Vec<String>> {
    let raw: Option<String> = tx
        .query_row(
            "SELECT tools FROM board_required_tools WHERE task_id=?",
            [id],
            |row| row.get(0),
        )
        .optional()?;
    Ok(raw
        .map(|value| serde_json::from_str(&value))
        .transpose()?
        .unwrap_or_default())
}

pub struct RemoteClaimContext {
    pub scope: Value,
    pub task: Value,
    pub required_tools: Vec<String>,
    pub instance_snapshot: String,
}

pub fn colony_progress(
    tx: &Transaction<'_>,
    root: &str,
    created_at: i64,
) -> PResult<(usize, usize, usize)> {
    Ok(tx.query_row(
        "SELECT (SELECT count(DISTINCT instance_id) FROM board_members WHERE root_id=?1 AND created_at>=?2),
                count(*) FILTER (WHERE state='completed'),count(*) FROM board_tasks
         WHERE root_id=?1 AND parent_id IS NOT NULL AND created_at>=?2",
        params![root, created_at],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
    )?)
}

pub fn run_control(tx: &Transaction<'_>, run: &str) -> PResult<Option<String>> {
    Ok(tx
        .query_row(
            "SELECT CASE
               WHEN p.run_id IS NOT NULL AND r.state='running' THEN 'pausing'
               WHEN p.run_id IS NOT NULL AND r.state='waiting' AND w.wake_at IS NULL THEN 'paused'
               WHEN p.run_id IS NOT NULL AND r.state='waiting' THEN 'resuming'
               WHEN r.state='waiting' AND json_extract(r.report,'$.wait.reason')='model_recovery'
                 THEN CASE WHEN json_extract(r.report,'$.wait.operator_requested') THEN 'resuming' ELSE 'retry_waiting' END
               WHEN r.state='running' AND c.closed=0 THEN 'running'
             END FROM runs r
             LEFT JOIN run_pauses p ON p.run_id=r.id
             LEFT JOIN run_input_cursors c ON c.run_id=r.id
             LEFT JOIN run_waits w ON w.run_id=r.id
             WHERE r.id=? AND r.cancel_requested=0",
            [run],
            |row| row.get(0),
        )
        .optional()?
        .flatten())
}

pub fn run_wait(tx: &Transaction<'_>, run: &str) -> PResult<Option<Value>> {
    let wait: Option<String> = tx
        .query_row(
            "SELECT json_extract(report,'$.wait') FROM runs WHERE id=? AND state='waiting'",
            [run],
            |row| row.get(0),
        )
        .optional()?
        .flatten();
    wait.map(|body| serde_json::from_str(&body).map_err(Into::into))
        .transpose()
}

pub fn can_continue(tx: &Transaction<'_>, root: &str) -> PResult<bool> {
    Ok(tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM runs r JOIN board_members m ON m.run_id=r.id
         JOIN run_input_cursors c ON c.run_id=r.id
         WHERE m.root_id=? AND r.state IN ('queued','running','waiting')
           AND r.cancel_requested=0 AND c.closed=0)",
        [root],
        |row| row.get(0),
    )?)
}

pub fn pending_questions(
    tx: &Transaction<'_>,
    root: &str,
    task: &str,
    at: i64,
) -> PResult<Vec<Value>> {
    let mut statement = tx.prepare(
        "SELECT json_extract(r.report,'$.question') FROM runs r JOIN board_members m ON m.run_id=r.id
         JOIN run_waits w ON w.run_id=r.id WHERE m.root_id=? AND (?=? OR m.task_id=?)
         AND r.state='waiting' AND w.wake_at IS NULL AND r.cancel_requested=0
         AND json_extract(r.report,'$.question.expires_at')>?
         AND json_extract(r.report,'$.question.id') IS NOT NULL ORDER BY r.created_at,r.rowid",
    )?;
    statement
        .query_map(params![root, task, root, task, at], |row| {
            row.get::<_, String>(0)
        })?
        .map(|row| Ok(serde_json::from_str(&row?)?))
        .collect()
}

pub fn progress(tx: &Transaction<'_>, task: &str, run: Option<&str>) -> PResult<Option<Value>> {
    let Some(run) = run else { return Ok(None) };
    let body: Option<String> = tx
        .query_row(
            "SELECT json_object('run_id',progress_run_id,'message',progress_message,'updated_at',progress_updated_at) FROM board_tasks WHERE id=? AND progress_run_id=?",
            params![task, run],
            |row| row.get(0),
        )
        .optional()?;
    body.map(|value| serde_json::from_str(&value).map_err(Into::into))
        .transpose()
}

pub fn reviews(tx: &Transaction<'_>, task: &str, limit: usize) -> PResult<Vec<Value>> {
    let mut statement = tx.prepare(
        "SELECT json_object('run_id',id,'decision',review_decision,'feedback',review_feedback,'author_kind',review_author_kind,'created_at',review_created_at) FROM runs WHERE review_task_id=? ORDER BY review_created_at DESC,review_order DESC LIMIT ?",
    )?;
    statement
        .query_map(params![task, limit], |row| row.get::<_, String>(0))?
        .map(|row| Ok(serde_json::from_str(&row?)?))
        .collect()
}

pub fn verification(tx: &Transaction<'_>, task: &str) -> PResult<Option<Value>> {
    let body: Option<String> = tx.query_row(
        "SELECT json(verification) FROM board_tasks WHERE id=?",
        [task],
        |row| row.get(0),
    )?;
    body.map(|value| serde_json::from_str(&value).map_err(Into::into))
        .transpose()
}

pub fn notes(tx: &Transaction<'_>, root: &str, limit: usize) -> PResult<Vec<Value>> {
    let mut statement = tx.prepare(
        "SELECT json_object('key',key,'revision',revision,'body',body,'status',status,'support_score',support_score) FROM board_notes WHERE root_id=? AND status='active' ORDER BY key LIMIT ?",
    )?;
    statement
        .query_map(params![root, limit], |row| row.get::<_, String>(0))?
        .map(|row| Ok(serde_json::from_str(&row?)?))
        .collect()
}

pub fn energy(tx: &Transaction<'_>, task: &str) -> PResult<Option<(i64, i64, i64, i64)>> {
    Ok(tx
        .query_row(
            "SELECT energy_budget,energy_reserved,energy_spent,energy_refunded FROM board_tasks WHERE id=? AND energy_budget IS NOT NULL",
            [task],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .optional()?)
}

pub fn task_ids(tx: &Transaction<'_>, root: Option<&str>) -> PResult<Vec<String>> {
    let mut statement = tx.prepare(
        "SELECT id FROM board_tasks WHERE (? IS NULL OR root_id=?) ORDER BY created_at,rowid",
    )?;
    Ok(statement
        .query_map(params![root, root], |row| row.get(0))?
        .collect::<Result<Vec<_>, _>>()?)
}

pub fn set_required_tools(tx: &Transaction<'_>, task: &str, tools: &[String]) -> PResult<()> {
    tx.execute(
        "INSERT INTO board_required_tools(task_id,tools) VALUES(?,?)",
        params![task, serde_json::to_string(tools)?],
    )?;
    Ok(())
}

pub fn update_progress(
    tx: &Transaction<'_>,
    task: &str,
    run: &str,
    message: &str,
    at: i64,
) -> PResult<bool> {
    Ok(tx.execute(
        "UPDATE board_tasks SET progress_run_id=?,progress_message=?,progress_updated_at=? WHERE id=?",
        params![run, message, at, task],
    )? > 0)
}

pub fn task_rework_state(tx: &Transaction<'_>, task: &str) -> PResult<usize> {
    Ok(tx.query_row(
        "SELECT rework_chain FROM board_tasks WHERE id=?",
        [task],
        |row| row.get(0),
    )?)
}

impl crate::Database {
    pub fn board_clarification_answer(&self, run: &str, task: &str) -> PResult<Option<String>> {
        self.transaction(|tx| clarification_answer(tx, run, task))
    }

    pub fn board_task_base(&self, task: &str) -> PResult<Option<Value>> {
        self.read_transaction(|tx| task_base(tx, task))
    }

    pub fn split_exists(&self, parent: &str, created_at: i64) -> PResult<bool> {
        self.transaction(|tx| split_exists(tx, parent, created_at))
    }

    pub fn attachment_exists(&self, task: &str) -> PResult<bool> {
        self.transaction(|tx| attachment_exists(tx, task))
    }

    pub fn workshop_local_device(&self) -> PResult<Option<String>> {
        self.transaction(workshop_local_device)
    }

    pub fn task_rework_state(&self, task: &str) -> PResult<usize> {
        let connection = self.lock()?;
        Ok(connection.query_row(
            "SELECT rework_chain FROM board_tasks WHERE id=?",
            [task],
            |row| row.get(0),
        )?)
    }
}

pub fn set_rework_state(
    tx: &Transaction<'_>,
    task: &str,
    chain: usize,
    not_before: i64,
) -> PResult<()> {
    tx.execute(
        "UPDATE board_tasks SET rework_chain=?,rework_not_before=? WHERE id=?",
        params![chain, not_before, task],
    )?;
    Ok(())
}

pub fn cooled_at(tx: &Transaction<'_>, task: &str) -> PResult<Option<i64>> {
    Ok(tx
        .query_row(
            "SELECT rework_not_before FROM board_tasks WHERE id=?",
            [task],
            |row| row.get(0),
        )
        .optional()?
        .flatten())
}

pub fn active_root_count(tx: &Transaction<'_>) -> PResult<usize> {
    Ok(tx.query_row(
        "SELECT count(*) FROM board_tasks t WHERE parent_id IS NULL AND
          (state IN ('pending','running','waiting') OR (state='completed'
            AND coalesce(json_extract(t.result,'$.completion_kind'),'review')='review' AND NOT EXISTS(
            SELECT 1 FROM runs v WHERE v.review_task_id=t.id AND v.id=t.run_id AND v.review_decision='accepted')))",
        [],
        |row| row.get(0),
    )?)
}

#[derive(Clone, Debug)]
pub struct BoardScope {
    pub root: String,
    pub task: String,
    pub agent: String,
    pub claimed: Option<String>,
    pub preset_name: String,
    pub preset_version: String,
    pub state: String,
    pub cancelled: bool,
    pub handoff: bool,
}

pub fn scope(tx: &Transaction<'_>, run: &str) -> PResult<Option<BoardScope>> {
    let row = tx
        .query_row(
            "SELECT a.root_id,a.task_id,a.instance_id,a.claimed_task_id,i.preset_name,i.preset_version,r.state,r.cancel_requested FROM board_members a JOIN runs r ON r.id=a.run_id JOIN instances i ON i.id=a.instance_id WHERE a.run_id=?",
            [run],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, Option<String>>(3)?,
                    row.get::<_, String>(4)?,
                    row.get::<_, String>(5)?,
                    row.get::<_, String>(6)?,
                    row.get::<_, bool>(7)?,
                ))
            },
        )
        .optional()?;
    let (root, task, agent, claimed, preset_name, preset_version, state, cancelled, handoff) =
        if let Some(row) = row {
            (
                row.0, row.1, row.2, row.3, row.4, row.5, row.6, row.7, false,
            )
        } else {
            let row = tx
                .query_row(
                    "WITH RECURSIVE chain(id, source_run_id, causation_id) AS (
                        SELECT id,source_run_id,causation_id FROM messages WHERE inbox_run_id=?1
                        UNION SELECT m.id,m.source_run_id,m.causation_id FROM messages m JOIN chain c ON m.id=c.causation_id
                    ), origin AS (
                        SELECT DISTINCT a.root_id FROM board_members a JOIN chain c ON c.source_run_id=a.run_id
                    ), roots AS (
                        SELECT root_id FROM origin
                        UNION SELECT peers.root_id FROM board_members peers JOIN messages b ON peers.instance_id=b.recipient_id
                        JOIN board_tasks t ON t.id=peers.root_id
                        WHERE b.inbox_run_id=?1 AND NOT EXISTS(SELECT 1 FROM origin) AND t.state IN ('pending','running')
                    )
                    SELECT t.id,t.id,i.id,NULL,i.preset_name,i.preset_version,r.state,r.cancel_requested
                    FROM roots JOIN board_tasks t ON t.id=roots.root_id JOIN messages b ON b.inbox_run_id=?1
                    JOIN runs r ON r.id=b.inbox_run_id JOIN instances i ON i.id=r.instance_id
                    WHERE (SELECT count(*) FROM roots)=1 AND t.state IN ('pending','running')",
                    [run],
                    |row| {
                        Ok((
                            row.get::<_, String>(0)?,
                            row.get::<_, String>(1)?,
                            row.get::<_, String>(2)?,
                            row.get::<_, Option<String>>(3)?,
                            row.get::<_, String>(4)?,
                            row.get::<_, String>(5)?,
                            row.get::<_, String>(6)?,
                            row.get::<_, bool>(7)?,
                        ))
                    },
                )
                .optional()?;
            let Some(row) = row else { return Ok(None) };
            (row.0, row.1, row.2, row.3, row.4, row.5, row.6, row.7, true)
        };
    Ok(Some(BoardScope {
        root,
        task,
        agent,
        claimed,
        preset_name,
        preset_version,
        state,
        cancelled,
        handoff,
    }))
}

pub fn previous_continuation(tx: &Transaction<'_>, task: &str) -> PResult<Option<(i64, usize)>> {
    Ok(tx
        .query_row(
            "SELECT seq,coalesce(json_extract(body,'$.attachment_start'),0) FROM events WHERE subject=? AND kind='task.input_received'
             AND json_extract(body,'$.mode')='continuation' ORDER BY seq DESC LIMIT 1",
            [task],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?)
}

pub fn prior_answers(tx: &Transaction<'_>, task: &str, root: &str) -> PResult<Vec<String>> {
    let mut statement = tx.prepare(
        "SELECT json_object('question',json_extract(e.body,'$.prompt'),'answer',i.text)
         FROM task_inputs i LEFT JOIN events e ON e.subject=i.run_id AND e.kind='run.question'
          AND json_extract(e.body,'$.id')=i.question_id
         WHERE i.root_id=?2 AND i.question_id IS NOT NULL AND i.run_id IN (
             SELECT id FROM runs WHERE review_task_id=?1 UNION
             SELECT json_extract(body,'$.previous_run_id') FROM events WHERE subject=?1 AND kind='board.task_requeued' UNION
             SELECT json_extract(body,'$.source_run_id') FROM events WHERE subject=?1 AND kind='board.task_transferred')
         ORDER BY i.seq DESC LIMIT 8",
    )?;
    statement
        .query_map(params![task, root], |row| row.get::<_, String>(0))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(Into::into)
}

impl crate::Database {
    pub fn previous_continuation(&self, task: &str) -> PResult<Option<(i64, usize)>> {
        self.transaction(|tx| previous_continuation(tx, task))
    }

    pub fn prior_answers(&self, task: &str, root: &str) -> PResult<Vec<String>> {
        self.transaction(|tx| prior_answers(tx, task, root))
    }
}

pub fn descendants(tx: &Transaction<'_>, task: &str) -> PResult<Vec<String>> {
    let mut statement = tx.prepare(
        "WITH RECURSIVE branch(id) AS (
            SELECT id FROM board_tasks WHERE id=?
            UNION ALL SELECT t.id FROM board_tasks t JOIN branch b ON t.parent_id=b.id
         ) SELECT id FROM branch",
    )?;
    statement
        .query_map([task], |row| row.get(0))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(Into::into)
}

pub fn active_member_runs(tx: &Transaction<'_>, task: &str) -> PResult<Vec<(String, String)>> {
    let mut statement = tx.prepare(
        "SELECT a.run_id,a.instance_id FROM board_members a JOIN runs r ON r.id=a.run_id
         WHERE ((a.task_id=? AND a.claimed_task_id IS NULL) OR a.claimed_task_id=?)
           AND r.state IN ('queued','running','waiting')",
    )?;
    statement
        .query_map(rusqlite::params![task, task], |row| {
            Ok((row.get(0)?, row.get(1)?))
        })?
        .collect::<Result<Vec<_>, _>>()
        .map_err(Into::into)
}

pub fn run_state(tx: &Transaction<'_>, run: &str) -> PResult<Option<String>> {
    Ok(tx
        .query_row("SELECT state FROM runs WHERE id=?", [run], |row| row.get(0))
        .optional()?)
}

pub fn request_run_cancel(tx: &Transaction<'_>, run: &str) -> PResult<()> {
    tx.execute("UPDATE runs SET cancel_requested=1 WHERE id=?", [run])?;
    Ok(())
}

pub fn completed_task_rows(
    tx: &Transaction<'_>,
    before: Option<i64>,
) -> PResult<Vec<(i64, String)>> {
    let mut statement = tx.prepare(
        "SELECT rowid,id FROM board_tasks WHERE state='completed' AND parent_id IS NULL
         AND coalesce(json_extract(result,'$.completion_kind'),'review')<>'reply'
         AND rowid < coalesce(?,9223372036854775807)
         ORDER BY rowid DESC LIMIT 51",
    )?;
    statement
        .query_map([before], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(Into::into)
}

impl crate::Database {
    pub fn completed_task_rows(&self, before: Option<i64>) -> PResult<Vec<(i64, String)>> {
        self.read_transaction(|tx| completed_task_rows(tx, before))
    }
}

pub fn snapshot_root_ids(tx: &Transaction<'_>, limit: usize) -> PResult<Vec<String>> {
    let mut statement = tx.prepare(
        "SELECT id FROM board_tasks t WHERE parent_id IS NULL ORDER BY
         (state IN ('scheduled','pending','running','waiting') OR
          (state='completed' AND coalesce(json_extract(t.result,'$.completion_kind'),'review')='review'
           AND NOT EXISTS(SELECT 1 FROM runs v WHERE v.review_task_id=t.id AND v.id=t.run_id AND v.review_decision='accepted')))
         DESC,coalesce((SELECT fired_at FROM board_schedule_fires WHERE task_id=t.id),created_at) DESC,rowid DESC LIMIT ?",
    )?;
    statement
        .query_map([limit], |row| row.get(0))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(Into::into)
}

pub fn root_agents(tx: &Transaction<'_>, root: &str) -> PResult<Vec<Value>> {
    let mut statement = tx.prepare(
        "SELECT json_object('instance_id',a.instance_id,'root_id',a.root_id,'task_id',a.task_id,'run_id',a.run_id,'claimed_task_id',a.claimed_task_id,'state',i.state,'preset_name',i.preset_name,'preset_version',i.preset_version) FROM board_members a JOIN instances i ON i.id=a.instance_id WHERE a.root_id=? AND a.run_id IS NOT NULL ORDER BY a.created_at,a.invitation_order",
    )?;
    statement
        .query_map([root], |row| row.get::<_, String>(0))?
        .map(|row| Ok(serde_json::from_str(&row?)?))
        .collect()
}

pub fn root_count(tx: &Transaction<'_>) -> PResult<usize> {
    Ok(tx.query_row(
        "SELECT count(*) FROM board_tasks WHERE parent_id IS NULL",
        [],
        |row| row.get(0),
    )?)
}

impl crate::Database {
    pub fn snapshot_root_ids(&self, limit: usize) -> PResult<Vec<String>> {
        self.read_transaction(|tx| snapshot_root_ids(tx, limit))
    }

    pub fn board_task_ids(&self, root: Option<&str>) -> PResult<Vec<String>> {
        self.read_transaction(|tx| task_ids(tx, root))
    }

    pub fn root_agents(&self, root: &str) -> PResult<Vec<Value>> {
        self.read_transaction(|tx| root_agents(tx, root))
    }

    pub fn board_root_count(&self) -> PResult<usize> {
        self.read_transaction(root_count)
    }
}

pub fn pending_candidates(
    tx: &Transaction<'_>,
    include_collaborative: bool,
    eligible_at: Option<i64>,
) -> PResult<Vec<(String, String, i64)>> {
    let mut statement = tx.prepare(
        "SELECT id,root_id,created_at FROM board_tasks
         WHERE (?1 OR collaboration=0) AND state='pending' AND route_state='unassigned'
           AND (?2 IS NULL OR routing_retry_at IS NULL OR routing_retry_at<=?2)
           AND root_id IN (SELECT id FROM board_tasks WHERE energy_budget+energy_refunded-energy_spent-energy_reserved>0)
         ORDER BY created_at,rowid LIMIT 64",
    )?;
    statement
        .query_map(params![include_collaborative, eligible_at], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        })?
        .collect::<Result<Vec<_>, _>>()
        .map_err(Into::into)
}

pub struct RoutingCandidate {
    pub id: String,
    pub root: String,
    pub created_at: i64,
    pub crowd: usize,
    pub trace_strength: f64,
    pub trace_updated_at: Option<i64>,
    pub available_energy: i64,
    pub cooled_at: Option<i64>,
}

impl crate::Database {
    pub fn routing_candidates(
        &self,
        include_collaborative: bool,
        eligible_at: Option<i64>,
    ) -> PResult<Vec<RoutingCandidate>> {
        self.transaction(|tx| {
            pending_candidates(tx, include_collaborative, eligible_at)?
                .into_iter()
                .map(|(id, root, created_at)| {
                    let crowd = active_member_count(tx, &root)?;
                    let trace = crate::repositories::traces::view(tx, &root, &id)?;
                    let (trace_strength, trace_updated_at) = trace
                        .map(|(_, strength, _, _, updated_at)| (strength, Some(updated_at)))
                        .unwrap_or((0.0, None));
                    let (budget, reserved, spent, refunded) =
                        crate::repositories::energy::balance(tx, &root)?;
                    let cooled_at = cooled_at(tx, &id)?;
                    Ok(RoutingCandidate {
                        id,
                        root,
                        created_at,
                        crowd,
                        trace_strength,
                        trace_updated_at,
                        available_energy: budget + refunded - spent - reserved,
                        cooled_at,
                    })
                })
                .collect()
        })
    }
}

pub fn active_member_count(tx: &Transaction<'_>, root: &str) -> PResult<usize> {
    Ok(tx.query_row(
        "SELECT count(*) FROM board_members a JOIN runs r ON r.id=a.run_id WHERE a.root_id=? AND r.state IN ('queued','running','waiting')",
        [root],
        |row| row.get(0),
    )?)
}

pub fn task_root(tx: &Transaction<'_>, task: &str) -> PResult<String> {
    Ok(tx.query_row(
        "SELECT root_id FROM board_tasks WHERE id=?",
        [task],
        |row| row.get(0),
    )?)
}

pub fn pending_approvals(
    tx: &Transaction<'_>,
    root: &str,
    task: &str,
    at: i64,
) -> PResult<Vec<Value>> {
    let mut statement = tx.prepare(
        "SELECT a.id,a.prompt,a.run_id,a.expires_at,c.mode FROM run_approvals a
         JOIN runs r ON r.id=a.run_id JOIN board_members m ON m.run_id=a.run_id
         LEFT JOIN task_approval_context c ON c.approval_id=a.id AND c.root_id=m.root_id
         WHERE m.root_id=?1 AND (?1=?2 OR m.task_id=?2) AND r.state='running' AND r.cancel_requested=0
           AND a.decision IS NULL AND a.expires_at>?3 AND NOT EXISTS(SELECT 1 FROM run_pauses p WHERE p.run_id=r.id)
         ORDER BY a.rowid",
    )?;
    statement
        .query_map(rusqlite::params![root, task, at], |row| {
            let mode = row.get::<_, Option<String>>(4)?;
            Ok(serde_json::json!({
                "id": row.get::<_, String>(0)?,
                "kind": "approval",
                "prompt": row.get::<_, String>(1)?,
                "run_id": row.get::<_, String>(2)?,
                "expires_at": row.get::<_, i64>(3)?,
                "choices": ["允许一次", "拒绝"],
                "approval_mode": mode,
                "can_allow_task": mode.is_some(),
            }))
        })?
        .collect::<Result<Vec<_>, _>>()
        .map_err(Into::into)
}

pub fn review_result(tx: &Transaction<'_>, task: &str, run: &str) -> PResult<Value> {
    let body: String = tx.query_row(
        "SELECT review_result FROM runs WHERE review_task_id=? AND id=?",
        rusqlite::params![task, run],
        |row| row.get(0),
    )?;
    Ok(serde_json::from_str(&body)?)
}

pub fn execution_profile(tx: &Transaction<'_>, run: &str) -> PResult<Option<Value>> {
    let body: Option<String> = tx
        .query_row(
            "SELECT body FROM events WHERE subject=? AND kind='execution.profile' ORDER BY seq DESC LIMIT 1",
            [run],
            |row| row.get(0),
        )
        .optional()?;
    body.map(|value| serde_json::from_str(&value).map_err(Into::into))
        .transpose()
}

pub fn audit_requested(tx: &Transaction<'_>, task: &str, audit: &str, run: &str) -> PResult<bool> {
    Ok(tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM events WHERE subject=? AND kind='board.audit_requested' AND json_extract(body,'$.id')=? AND json_extract(body,'$.source_run_id')=?)",
        rusqlite::params![task, audit, run],
        |row| row.get(0),
    )?)
}

pub fn instance_snapshot(tx: &Transaction<'_>, instance: &str) -> PResult<String> {
    Ok(tx.query_row(
        "SELECT snapshot FROM instances WHERE id=?",
        [instance],
        |row| row.get(0),
    )?)
}

impl crate::Database {
    pub fn instance_snapshot(&self, instance: &str) -> PResult<String> {
        let connection = self.lock()?;
        Ok(connection.query_row(
            "SELECT snapshot FROM instances WHERE id=?",
            [instance],
            |row| row.get(0),
        )?)
    }
}

pub fn progress_owner(
    tx: &Transaction<'_>,
    parent: &str,
) -> PResult<Option<(String, Option<String>)>> {
    Ok(tx.query_row("SELECT run_id,parent_id FROM board_tasks WHERE id=? AND state IN ('running','waiting') AND run_id IS NOT NULL", [parent], |row| Ok((row.get(0)?,row.get(1)?))).optional()?)
}

pub fn workshop_progress_counts(
    tx: &Transaction<'_>,
    parent: &str,
    cycle: i64,
) -> PResult<(usize, usize)> {
    Ok(tx.query_row("SELECT count(*) FILTER(WHERE b.state='completed'),count(*) FROM board_opportunities o JOIN board_tasks b ON b.id=o.task_id WHERE o.root_id=? AND o.cycle=? AND b.error IS NOT 'goal_covered'", rusqlite::params![parent,cycle], |row| Ok((row.get(0)?,row.get(1)?)))?)
}

pub fn child_progress_counts(
    tx: &Transaction<'_>,
    parent: &str,
    run: &str,
) -> PResult<(usize, usize)> {
    Ok(tx.query_row("SELECT count(*) FILTER(WHERE state='completed'),count(*) FROM board_tasks WHERE parent_id=?1 AND source_run_id=?2", rusqlite::params![parent,run], |row| Ok((row.get(0)?,row.get(1)?)))?)
}

pub fn completed_child_summaries(
    tx: &Transaction<'_>,
    parent: &str,
) -> PResult<Vec<(String, String, Option<String>)>> {
    let mut statement=tx.prepare("SELECT id,title,substr(json_extract(result,'$.output'),1,240) FROM board_tasks WHERE parent_id=?1 AND state='completed' AND created_at >= (SELECT created_at FROM board_tasks WHERE id=?1) ORDER BY finished_at DESC LIMIT 4")?;
    statement
        .query_map([parent], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(Into::into)
}

pub fn direct_children_since(tx: &Transaction<'_>, anchor: &str) -> PResult<Vec<String>> {
    let mut statement=tx.prepare("SELECT id FROM board_tasks WHERE parent_id=?1 AND created_at >= (SELECT created_at FROM board_tasks WHERE id=?1) ORDER BY created_at,rowid")?;
    statement
        .query_map([anchor], |row| row.get(0))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(Into::into)
}

impl crate::Database {
    pub fn direct_children_since(&self, anchor: &str) -> PResult<Vec<String>> {
        self.transaction(|tx| direct_children_since(tx, anchor))
    }
}

pub fn previous_input_seq(tx: &Transaction<'_>, task: &str) -> PResult<i64> {
    Ok(tx.query_row(
        "SELECT coalesce(max(seq),0) FROM task_inputs WHERE root_id=? AND run_id IS NULL",
        [task],
        |row| row.get(0),
    )?)
}

pub fn reset_for_continuation(
    tx: &Transaction<'_>,
    task: &str,
    title: &str,
    instructions: &str,
    acceptance: &str,
    created_at: i64,
) -> PResult<()> {
    tx.execute("UPDATE board_tasks SET title=?,instructions=?,acceptance=?,state='pending',created_at=?,route_state='unassigned',route_reason=NULL,instance_id=NULL,run_id=NULL,result=NULL,finished_at=NULL,error=NULL,progress_run_id=NULL,progress_message=NULL,progress_updated_at=NULL,retry_attempts=0,rework_chain=0,rework_not_before=NULL,routing_order=NULL,routing_attempts=0,routing_retry_at=NULL,routing_state=NULL,routing_error=NULL,routing_model=NULL WHERE id=?", rusqlite::params![title,instructions,acceptance,created_at,task])?;
    Ok(())
}

pub fn task_created_at(tx: &Transaction<'_>, task: &str) -> PResult<i64> {
    Ok(tx.query_row(
        "SELECT created_at FROM board_tasks WHERE id=?",
        [task],
        |row| row.get(0),
    )?)
}

pub fn peer_web_receipt(
    tx: &Transaction<'_>,
    root: &str,
    run: &str,
    since: i64,
    url: &str,
) -> PResult<Option<(i64, String)>> {
    Ok(tx
        .query_row(
            "SELECT e.at,json_extract(e.body,'$.data.output.content')
             FROM board_members m JOIN events e ON e.subject=m.run_id
             WHERE m.root_id=?1 AND e.kind='execution.tool_completed'
               AND (m.run_id<>?2 OR json_extract(e.body,'$.data.receipt.outcome')='error')
               AND e.at>=?3 AND json_extract(e.body,'$.data.call.name')='web.read'
               AND json_extract(e.body,'$.data.call.arguments.url')=?4
               AND json_extract(e.body,'$.data.output.content.reused_at') IS NULL
               AND (json_extract(e.body,'$.data.receipt.outcome')='error' OR
                   (json_extract(e.body,'$.data.receipt.outcome')='returned'
               AND json_extract(e.body,'$.data.call.arguments.find') IS NULL
               AND json_extract(e.body,'$.data.call.arguments.selector') IS NULL
               AND json_extract(e.body,'$.data.call.arguments.byte_offset') IS NULL
               AND coalesce(json_extract(e.body,'$.data.call.arguments.format'),'markdown')='markdown'))
             ORDER BY e.seq DESC LIMIT 1",
            params![root, run, since, url],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?)
}

pub fn clarification_answer(
    tx: &Transaction<'_>,
    run: &str,
    task: &str,
) -> PResult<Option<String>> {
    Ok(tx.query_row("SELECT i.text FROM runs r JOIN task_inputs i ON i.run_id=r.id AND i.question_id=json_extract(r.report,'$.question.id') WHERE r.id=?1 AND NOT EXISTS(SELECT 1 FROM run_approvals WHERE run_id=?1) AND NOT EXISTS(SELECT 1 FROM run_pauses WHERE run_id=?1) AND NOT EXISTS(SELECT 1 FROM run_followups WHERE run_id=?1) AND NOT EXISTS(SELECT 1 FROM task_inputs WHERE run_id=?1 AND question_id IS NULL) AND NOT EXISTS(SELECT 1 FROM board_tasks WHERE source_run_id=?1) AND NOT EXISTS(SELECT 1 FROM events WHERE subject=?1 AND kind='execution.tool_started' AND json_extract(body,'$.data.call.name') NOT IN ('session.ask_user','tool_load','skill_load')) AND NOT EXISTS(SELECT 1 FROM events WHERE subject=?2 AND kind='board.task_transferred')", rusqlite::params![run,task], |row| row.get(0)).optional()?)
}

pub fn close_input_cursor(tx: &Transaction<'_>, run: &str) -> PResult<()> {
    tx.execute(
        "UPDATE run_input_cursors SET closed=1 WHERE run_id=?",
        [run],
    )?;
    Ok(())
}

pub fn reset_for_transfer(tx: &Transaction<'_>, task: &str) -> PResult<()> {
    tx.execute(
        "UPDATE board_tasks SET state='pending',route_state='unassigned',instance_id=NULL,run_id=NULL WHERE id=?",
        [task],
    )?;
    Ok(())
}

pub fn set_route(
    tx: &Transaction<'_>,
    task: &str,
    name: &str,
    version: &str,
    reason: &str,
) -> PResult<()> {
    tx.execute(
        "UPDATE board_tasks SET route_state='provisioned',preset_name=?,preset_version=?,route_reason=? WHERE id=?",
        params![name, version, reason, task],
    )?;
    Ok(())
}

pub fn set_operator_follow_up_route(
    tx: &Transaction<'_>,
    task: &str,
    name: &str,
    version: &str,
) -> PResult<()> {
    tx.execute(
        "UPDATE board_tasks SET route_state='provisioned',preset_name=?,preset_version=?,route_reason='operator_directed_follow_up' WHERE id=?",
        params![name, version, task],
    )?;
    Ok(())
}

pub fn recall_instance(
    tx: &Transaction<'_>,
    agent: &str,
    snapshot: &str,
    at: i64,
) -> PResult<bool> {
    Ok(tx.execute(
        "UPDATE instances SET state='busy',snapshot=? WHERE id=? AND state IN ('terminated','ready','suspended') AND (expires_at IS NULL OR expires_at>?) AND NOT EXISTS(SELECT 1 FROM runs WHERE instance_id=? AND state IN ('queued','running','waiting'))",
        params![snapshot, agent, at, agent],
    )? == 1)
}

pub fn recall_member(
    tx: &Transaction<'_>,
    agent: &str,
    root: &str,
    task: &str,
    run: &str,
    at: i64,
) -> PResult<bool> {
    Ok(tx.execute(
        "UPDATE board_members SET run_id=?,task_id=?,processed=0,claimed_task_id=NULL,created_at=?, invitation_order=(SELECT coalesce(max(invitation_order),0)+1 FROM board_members) WHERE instance_id=? AND root_id=? AND processed=1",
        params![run, task, at, agent, root],
    )? == 1)
}

pub fn insert_portable_task(tx: &Transaction<'_>, task: &str) -> PResult<()> {
    tx.execute(
        "INSERT INTO board_portable_tasks(task_id) VALUES(?)",
        [task],
    )?;
    Ok(())
}

pub fn insert_evidence_sources(
    tx: &Transaction<'_>,
    task: &str,
    worker: &str,
    at: i64,
) -> PResult<usize> {
    Ok(tx.execute(
        "INSERT INTO board_evidence_sources(task_id,worker_id,label) SELECT ?,worker_id,label FROM workshop_sources WHERE worker_id=? AND available_until>?",
        params![task, worker, at],
    )?)
}

pub fn workshop_local_device(tx: &Transaction<'_>) -> PResult<Option<String>> {
    if !tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='workshop_membership')",
        [],
        |row| row.get::<_, bool>(0),
    )? {
        return Ok(None);
    }
    Ok(tx
        .query_row(
            "SELECT json_extract(body,'$.device') FROM workshop_membership WHERE id=1",
            [],
            |row| row.get(0),
        )
        .optional()?)
}

#[derive(Debug)]
pub struct UnprocessedMember {
    pub run: String,
    pub instance: String,
    pub task: String,
    pub claimed: Option<String>,
    pub state: String,
    pub report: Option<String>,
    pub preset_name: String,
    pub preset_version: String,
}

pub fn unprocessed_members(tx: &Transaction<'_>) -> PResult<Vec<UnprocessedMember>> {
    let mut statement = tx.prepare(
        "SELECT a.run_id,a.instance_id,a.task_id,a.claimed_task_id,r.state,r.report,i.preset_name,i.preset_version FROM board_members a JOIN runs r ON r.id=a.run_id JOIN instances i ON i.id=a.instance_id WHERE a.processed=0 AND r.state NOT IN ('queued','running','waiting') ORDER BY a.created_at,a.invitation_order",
    )?;
    statement
        .query_map([], |row| {
            Ok(UnprocessedMember {
                run: row.get(0)?,
                instance: row.get(1)?,
                task: row.get(2)?,
                claimed: row.get(3)?,
                state: row.get(4)?,
                report: row.get(5)?,
                preset_name: row.get(6)?,
                preset_version: row.get(7)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()
        .map_err(Into::into)
}

pub fn active_member_total(tx: &Transaction<'_>) -> PResult<usize> {
    Ok(tx.query_row("SELECT count(*) FROM board_members a JOIN runs r ON r.id=a.run_id WHERE r.state IN ('queued','running','waiting')", [], |row| row.get(0))?)
}
pub fn split_exists(tx: &Transaction<'_>, parent: &str, created_at: i64) -> PResult<bool> {
    Ok(tx.query_row("SELECT EXISTS(SELECT 1 FROM board_tasks WHERE parent_id=?1 AND created_at>=?2) AND (SELECT count(*) FROM board_tasks WHERE parent_id=?1)>coalesce((SELECT review_split_count FROM runs WHERE review_task_id=?1 AND review_decision='changes_requested' AND review_created_at>=?2 ORDER BY review_created_at DESC,review_order DESC LIMIT 1),0)", rusqlite::params![parent,created_at], |row| row.get(0))?)
}
pub fn attachment_exists(tx: &Transaction<'_>, task: &str) -> PResult<bool> {
    Ok(tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM board_task_attachments WHERE task_id=?)",
        [task],
        |row| row.get(0),
    )?)
}

impl Database {
    pub fn remote_claim_context(&self, run: &str, task: &str) -> PResult<RemoteClaimContext> {
        self.transaction(|tx| {
            let scope = crate::repositories::board::scope(tx, run)?
                .ok_or_else(|| crate::fault(403, "board_run_not_authorized"))?;
            if scope.state != "running" || scope.cancelled {
                return Err(crate::fault(403, "board_run_not_active"));
            }
            let root_state = task_base(tx, &scope.root)?
                .and_then(|task| task["state"].as_str().map(str::to_owned))
                .ok_or_else(|| crate::fault(404, "board_task_not_found"))?;
            if ["failed", "blocked", "cancelled", "completed"].contains(&root_state.as_str()) {
                return Err(crate::fault(403, "board_root_not_active"));
            }
            let task_view =
                task_base(tx, task)?.ok_or_else(|| crate::fault(404, "board_task_not_found"))?;
            let required_tools = task_tools(tx, task)?;
            let snapshot = instance_snapshot(tx, &scope.agent)?;
            Ok(RemoteClaimContext {
                scope: serde_json::json!({
                    "handoff":scope.handoff,
                    "root_id":scope.root,
                    "task_id":scope.task,
                    "target_task_id":scope.task,
                    "instance_id":scope.agent,
                    "claimed_task_id":scope.claimed,
                    "preset_name":scope.preset_name,
                    "preset_version":scope.preset_version,
                    "run_id":run
                }),
                task: task_view,
                required_tools,
                instance_snapshot: snapshot,
            })
        })
    }

    pub fn active_board_scope(&self, run: &str) -> PResult<Value> {
        self.transaction(|tx| {
            let scope =
                scope(tx, run)?.ok_or_else(|| crate::fault(403, "board_run_not_authorized"))?;
            if scope.state != "running" || scope.cancelled {
                return Err(crate::fault(403, "board_run_not_active"));
            }
            let root_state = task_base(tx, &scope.root)?
                .and_then(|task| task["state"].as_str().map(str::to_owned))
                .ok_or_else(|| crate::fault(404, "board_task_not_found"))?;
            if ["failed", "blocked", "cancelled", "completed"].contains(&root_state.as_str()) {
                return Err(crate::fault(403, "board_root_not_active"));
            }
            Ok(serde_json::json!({
                "handoff": scope.handoff,
                "root_id": scope.root,
                "task_id": scope.task,
                "target_task_id": scope.task,
                "instance_id": scope.agent,
                "claimed_task_id": scope.claimed,
                "preset_name": scope.preset_name,
                "preset_version": scope.preset_version,
                "run_id": run,
            }))
        })
    }

    pub fn peer_web_receipt(
        &self,
        run: &str,
        url: &str,
        since: i64,
    ) -> PResult<Option<(i64, String)>> {
        self.transaction(|tx| {
            let scope =
                scope(tx, run)?.ok_or_else(|| crate::fault(403, "board_run_not_authorized"))?;
            if scope.state != "running" || scope.cancelled {
                return Err(crate::fault(403, "board_run_not_active"));
            }
            let root_state = task_base(tx, &scope.root)?
                .and_then(|task| task["state"].as_str().map(str::to_owned))
                .ok_or_else(|| crate::fault(404, "board_task_not_found"))?;
            if ["failed", "blocked", "cancelled", "completed"].contains(&root_state.as_str()) {
                return Err(crate::fault(403, "board_root_not_active"));
            }
            let created_at = task_created_at(tx, &scope.root)?;
            peer_web_receipt(tx, &scope.root, run, since.max(created_at), url)
        })
    }

    pub fn board_run_scope(&self, run: &str) -> PResult<Option<Value>> {
        self.transaction(|tx| {
            Ok(scope(tx, run)?.map(|scope| {
                serde_json::json!({
                    "handoff": scope.handoff,
                    "root_id": scope.root,
                    "task_id": scope.task,
                    "target_task_id": scope.task,
                    "instance_id": scope.agent,
                    "claimed_task_id": scope.claimed,
                    "preset_name": scope.preset_name,
                    "preset_version": scope.preset_version,
                    "run_id": run,
                })
            }))
        })
    }

    pub fn pending_root_tasks(
        &self,
        self_select: bool,
        now: i64,
        preset_name: &str,
        preset_version: &str,
    ) -> PResult<Vec<String>> {
        let connection = self.lock()?;
        let mut statement = connection.prepare(
            "SELECT id FROM board_tasks
             WHERE parent_id IS NULL AND state='pending'
               AND (collaboration=0 OR NOT ?)
               AND route_state='unassigned' AND result IS NULL
               AND energy_budget+energy_refunded-energy_spent-energy_reserved>0
               AND (routing_retry_at IS NULL OR routing_retry_at<=?)
               AND EXISTS (SELECT 1 FROM presets
                           WHERE name=? AND version=? AND retired=0)
             ORDER BY created_at,rowid LIMIT 8",
        )?;
        Ok(statement
            .query_map(
                params![self_select, now, preset_name, preset_version],
                |row| row.get(0),
            )?
            .collect::<Result<Vec<_>, _>>()?)
    }

    pub fn preset_available(&self, name: &str, version: &str) -> PResult<bool> {
        let connection = self.lock()?;
        Ok(connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM presets WHERE name=? AND version=? AND retired=0)",
            params![name, version],
            |row| row.get(0),
        )?)
    }

    pub fn active_board_members(&self, root: &str) -> PResult<usize> {
        let connection = self.lock()?;
        Ok(connection.query_row(
            "SELECT count(*) FROM board_members a JOIN runs r ON r.id=a.run_id
             WHERE a.root_id=? AND r.state IN ('queued','running','waiting')",
            [root],
            |row| row.get(0),
        )?)
    }

    pub fn board_routing_status(&self) -> PResult<Vec<Value>> {
        let connection = self.lock()?;
        let mut statement = connection.prepare(
            "SELECT json_object('task_id',id,'attempts',routing_attempts,
                'retry_at',routing_retry_at,'state',routing_state,
                'error',routing_error,'model',json(routing_model))
             FROM board_tasks WHERE routing_order IS NOT NULL
             ORDER BY routing_order DESC LIMIT 200",
        )?;
        statement
            .query_map([], |row| row.get::<_, String>(0))?
            .map(|row| Ok(serde_json::from_str(&row?)?))
            .collect()
    }

    /// Permanently delete a task tree together with its artifacts, runs, sessions,
    /// board metadata, and workshop turn records so nothing lingers in history or delivery lists.
    pub fn delete_board_task_tree(&self, id: &str) -> PResult<Value> {
        let mut connection = self.lock()?;
        let root_id: Option<String> = connection
            .query_row(
                "SELECT root_id FROM board_tasks WHERE id = ?1",
                [id],
                |row| row.get(0),
            )
            .optional()?;
        let Some(root_id) = root_id else {
            return Ok(serde_json::json!({
                "deleted": false,
                "root_id": id,
                "tasks_deleted": 0,
                "artifacts_deleted": 0,
                "runs_deleted": 0,
            }));
        };

        // Gather all task IDs, run IDs, and instance IDs belonging to this task tree.
        let mut task_ids: Vec<String> = {
            let mut stmt = connection.prepare(
                "SELECT id FROM board_tasks WHERE root_id = ?1 OR id = ?1",
            )?;
            stmt.query_map([&root_id], |r| r.get(0))?
                .collect::<Result<Vec<_>, _>>()?
        };
        if !task_ids.iter().any(|t| t == &root_id) {
            task_ids.push(root_id.clone());
        }

        let mut run_id_set = std::collections::BTreeSet::<String>::new();
        let mut instance_id_set = std::collections::BTreeSet::<String>::new();
        {
            let mut stmt = connection.prepare(
                "SELECT run_id, source_run_id, progress_run_id, instance_id
                 FROM board_tasks WHERE root_id = ?1 OR id = ?1",
            )?;
            let mut rows = stmt.query([&root_id])?;
            while let Some(row) = rows.next()? {
                for col in 0..3 {
                    if let Some(rid) = row.get::<_, Option<String>>(col)? {
                        run_id_set.insert(rid);
                    }
                }
                if let Some(iid) = row.get::<_, Option<String>>(3)? {
                    instance_id_set.insert(iid);
                }
            }
        }
        {
            let mut stmt = connection.prepare(
                "SELECT run_id, instance_id FROM board_members WHERE root_id = ?1",
            )?;
            let mut rows = stmt.query([&root_id])?;
            while let Some(row) = rows.next()? {
                if let Some(rid) = row.get::<_, Option<String>>(0)? {
                    run_id_set.insert(rid);
                }
                if let Some(iid) = row.get::<_, Option<String>>(1)? {
                    instance_id_set.insert(iid);
                }
            }
        }
        {
            let mut stmt = connection.prepare(
                "SELECT id, instance_id FROM runs WHERE review_task_id IN (SELECT id FROM board_tasks WHERE root_id = ?1 OR id = ?1)",
            )?;
            let mut rows = stmt.query([&root_id])?;
            while let Some(row) = rows.next()? {
                if let Some(rid) = row.get::<_, Option<String>>(0)? {
                    run_id_set.insert(rid);
                }
                if let Some(iid) = row.get::<_, Option<String>>(1)? {
                    instance_id_set.insert(iid);
                }
            }
        }
        let run_ids: Vec<String> = run_id_set.into_iter().collect();
        let instance_ids: Vec<String> = instance_id_set.into_iter().collect();

        let _ = connection.execute_batch("PRAGMA foreign_keys = OFF;");
        let tx_result = (|| -> rusqlite::Result<(usize, usize, usize)> {
            let tx = connection.transaction()?;

            let mut artifacts_deleted = 0usize;
            for rid in &run_ids {
                artifacts_deleted += tx.execute("DELETE FROM workspace_artifacts WHERE run_id = ?1", [rid])?;
                tx.execute("DELETE FROM workspace_changes WHERE run_id = ?1", [rid])?;
                tx.execute("DELETE FROM workshop_run_inputs WHERE run_id = ?1", [rid])?;
                tx.execute("DELETE FROM workshop_turns WHERE run_id = ?1", [rid])?;
                tx.execute("DELETE FROM run_approvals WHERE run_id = ?1", [rid])?;
                tx.execute("DELETE FROM run_attachments WHERE run_id = ?1", [rid])?;
                tx.execute("DELETE FROM run_followups WHERE run_id = ?1", [rid])?;
                tx.execute("DELETE FROM run_input_cursors WHERE run_id = ?1", [rid])?;
                tx.execute("DELETE FROM run_leases WHERE run_id = ?1", [rid])?;
                tx.execute("DELETE FROM run_pauses WHERE run_id = ?1", [rid])?;
                tx.execute("DELETE FROM run_usage WHERE run_id = ?1", [rid])?;
                tx.execute("DELETE FROM run_waits WHERE run_id = ?1", [rid])?;
                tx.execute("DELETE FROM run_configs WHERE run_id = ?1", [rid])?;
                tx.execute("DELETE FROM task_approval_context WHERE run_id = ?1", [rid])?;
                tx.execute("DELETE FROM task_inputs WHERE run_id = ?1", [rid])?;
                tx.execute("DELETE FROM tool_effects WHERE run_id = ?1", [rid])?;
                tx.execute("DELETE FROM remote_run_dispatches WHERE run_id = ?1", [rid])?;
                tx.execute("DELETE FROM messages WHERE source_run_id = ?1 OR inbox_run_id = ?1", [rid])?;
                tx.execute("DELETE FROM events WHERE subject = ?1", [rid])?;
            }

            for iid in &instance_ids {
                artifacts_deleted += tx.execute("DELETE FROM workspace_artifacts WHERE instance_id = ?1", [iid])?;
                tx.execute("DELETE FROM workspace_changes WHERE instance_id = ?1", [iid])?;
                tx.execute("DELETE FROM workspace_versions WHERE instance_id = ?1", [iid])?;
                tx.execute("DELETE FROM session_events WHERE instance_id = ?1", [iid])?;
                tx.execute("DELETE FROM session_headers WHERE instance_id = ?1", [iid])?;
                tx.execute("DELETE FROM messages WHERE sender_instance_id = ?1 OR recipient_id = ?1", [iid])?;
                tx.execute("DELETE FROM ant_instances WHERE instance_id = ?1", [iid])?;
                tx.execute("DELETE FROM swarm_incarnations WHERE instance_id = ?1", [iid])?;
                tx.execute("DELETE FROM fleet_slots WHERE instance_id = ?1", [iid])?;
                tx.execute("DELETE FROM instances WHERE id = ?1", [iid])?;
                tx.execute("DELETE FROM events WHERE subject = ?1", [iid])?;
            }

            let mut runs_deleted = 0usize;
            for rid in &run_ids {
                runs_deleted += tx.execute("DELETE FROM runs WHERE id = ?1", [rid])?;
            }

            for tid in &task_ids {
                tx.execute("DELETE FROM workshop_task_origins WHERE task_id = ?1", [tid])?;
                tx.execute("DELETE FROM board_task_attachments WHERE task_id = ?1", [tid])?;
                tx.execute("DELETE FROM board_traces WHERE task_id = ?1", [tid])?;
                tx.execute("DELETE FROM board_verifications WHERE task_id = ?1", [tid])?;
                tx.execute("DELETE FROM board_required_tools WHERE task_id = ?1", [tid])?;
                tx.execute("DELETE FROM board_portable_tasks WHERE task_id = ?1", [tid])?;
                tx.execute("DELETE FROM board_conversation_context WHERE task_id = ?1", [tid])?;
                tx.execute("DELETE FROM board_evidence_sources WHERE task_id = ?1", [tid])?;
                tx.execute("DELETE FROM board_file_watches WHERE task_id = ?1", [tid])?;
                tx.execute("DELETE FROM board_probes WHERE task_id = ?1", [tid])?;
                tx.execute("DELETE FROM board_title_jobs WHERE task_id = ?1", [tid])?;
                tx.execute("UPDATE board_schedules SET last_task_id = NULL WHERE last_task_id = ?1", [tid])?;
                tx.execute("DELETE FROM events WHERE subject = ?1", [tid])?;
            }

            tx.execute("DELETE FROM board_members WHERE root_id = ?1", [&root_id])?;
            tx.execute("DELETE FROM board_notes WHERE root_id = ?1", [&root_id])?;
            tx.execute("DELETE FROM board_opportunities WHERE root_id = ?1", [&root_id])?;
            tx.execute("DELETE FROM board_coverage WHERE root_id = ?1", [&root_id])?;
            tx.execute("DELETE FROM board_assists WHERE root_id = ?1", [&root_id])?;
            tx.execute("DELETE FROM board_settlement_followups WHERE root_id = ?1", [&root_id])?;
            tx.execute("DELETE FROM events WHERE subject = ?1", [&root_id])?;

            let tasks_deleted = tx.execute(
                "DELETE FROM board_tasks WHERE root_id = ?1 OR id = ?1",
                [&root_id],
            )?;

            tx.execute(
                "DELETE FROM fleets WHERE id NOT IN (SELECT DISTINCT fleet_id FROM fleet_slots)",
                [],
            )?;

            tx.commit()?;
            Ok((tasks_deleted, artifacts_deleted, runs_deleted))
        })();
        let _ = connection.execute_batch("PRAGMA foreign_keys = ON;");

        let (tasks_deleted, artifacts_deleted, runs_deleted) = tx_result?;
        Ok(serde_json::json!({
            "deleted": true,
            "root_id": root_id,
            "tasks_deleted": tasks_deleted,
            "artifacts_deleted": artifacts_deleted,
            "runs_deleted": runs_deleted,
        }))
    }
}
