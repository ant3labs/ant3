//! Board state writes used by the collaboration host under its existing transaction.
use crate::{PResult, fault};
use rusqlite::{OptionalExtension, Transaction, params};
use serde_json::Value;

pub struct TaskInsert<'a> {
    pub id: &'a str,
    pub root: &'a str,
    pub parent: Option<&'a str>,
    pub title: &'a str,
    pub instructions: &'a str,
    pub acceptance: &'a str,
    pub depth: usize,
    pub source: Option<&'a str>,
    pub state: &'a str,
    pub created_at: i64,
}

pub fn insert_task(tx: &Transaction<'_>, task: TaskInsert<'_>) -> PResult<()> {
    tx.execute(
        "INSERT INTO board_tasks(id,root_id,parent_id,title,instructions,acceptance,state,depth,source_run_id,created_at) VALUES(?,?,?,?,?,?,?,?,?,?)",
        params![task.id,task.root,task.parent,task.title,task.instructions,task.acceptance,task.state,task.depth,task.source,task.created_at],
    )?;
    Ok(())
}

pub fn set_root_policy(
    tx: &Transaction<'_>,
    id: &str,
    collaboration: bool,
    review_level: &str,
    verification: Option<&str>,
) -> PResult<()> {
    tx.execute(
        "UPDATE board_tasks SET collaboration=?,review_level=?,verification=? WHERE id=?",
        params![collaboration, review_level, verification, id],
    )?;
    Ok(())
}

pub fn settle(
    tx: &Transaction<'_>,
    task: &str,
    state: &str,
    error: Option<&str>,
    at: i64,
) -> PResult<()> {
    tx.execute(
        "UPDATE board_tasks SET state=?,error=?,finished_at=? WHERE id=?",
        params![state, error, at, task],
    )?;
    Ok(())
}

/// Cancel a board branch and all active executions owned by its descendants.
///
/// This command owns the complete persistent transition. Callers provide the
/// reason and the conservative cost used when a parked run has no usage
/// report. Business layers do not receive a transaction or compose these SQL
/// operations themselves.
pub fn cancel_descendants(
    tx: &Transaction<'_>,
    task: &str,
    reason: &str,
    at: i64,
    unknown_cost: i64,
) -> PResult<()> {
    for descendant in crate::repositories::board::descendants(tx, task)? {
        let Some(view) = crate::repositories::board::task_base(tx, &descendant)? else {
            continue;
        };
        if matches!(
            view["state"].as_str(),
            Some("scheduled" | "staged" | "pending" | "running" | "waiting")
        ) {
            crate::repositories::schedules::delete_schedule(tx, &descendant)?;
            settle(tx, &descendant, "cancelled", Some(reason), at)?;
            crate::repositories::events::append_tx(
                tx,
                "board.task_settled",
                &descendant,
                &serde_json::json!({"state":"cancelled","error":reason}),
                at,
            )?;
        }
        for (run, agent) in crate::repositories::board::active_member_runs(tx, &descendant)? {
            let state = crate::repositories::board::run_state(tx, &run)?
                .ok_or_else(|| crate::fault(404, "run_not_found"))?;
            if state == "running" {
                crate::repositories::board::request_run_cancel(tx, &run)?;
            } else {
                crate::repositories::lifecycle::cancel_parked_run_tx(
                    tx,
                    &run,
                    &agent,
                    at,
                    unknown_cost,
                )?;
            }
            crate::repositories::lifecycle::drain_tx(tx, &agent, false, at)?;
        }
    }
    Ok(())
}

pub struct CancelScheduleCommand<'a> {
    pub scope: &'a str,
    pub key: &'a str,
    pub fingerprint: &'a str,
    pub task: &'a str,
    pub reason: &'a str,
    pub at: i64,
    pub unknown_cost: i64,
}

impl crate::Database {
    pub fn cancel_board_branch(
        &self,
        task: &str,
        reason: &str,
        at: i64,
        unknown_cost: i64,
    ) -> PResult<()> {
        self.immediate_transaction(|tx| cancel_descendants(tx, task, reason, at, unknown_cost))
    }

    pub fn cancel_schedule_command(
        &self,
        command: CancelScheduleCommand<'_>,
    ) -> PResult<serde_json::Value> {
        self.immediate_transaction(|tx| {
            if let Some(value) = replay(tx, command.scope, command.key, command.fingerprint)? {
                return Ok(value);
            }
            crate::repositories::schedules::schedule_record(tx, command.task)?
                .ok_or_else(|| crate::fault(404, "schedule_not_found"))?;
            cancel_descendants(
                tx,
                command.task,
                command.reason,
                command.at,
                command.unknown_cost,
            )?;
            let response = serde_json::json!({"id":command.task,"state":"cancelled"});
            crate::repositories::events::append_tx(
                tx,
                "board.schedule_changed",
                command.task,
                &serde_json::json!({"action":"cancel","schedule":response}),
                command.at,
            )?;
            receipt(
                tx,
                command.scope,
                command.key,
                command.fingerprint,
                response,
            )
        })
    }
}

pub fn claim(
    tx: &Transaction<'_>,
    task: &str,
    instance: &str,
    run: &str,
    self_selected: bool,
) -> PResult<()> {
    if !self_selected {
        let changed = tx.execute("UPDATE board_tasks SET state='running',instance_id=?,run_id=? WHERE id=? AND state='pending' AND route_state='provisioned'",
            params![instance,run,task])?;
        if changed != 1 {
            return Err(fault(409, "board_task_already_claimed"));
        }
    }
    tx.execute(
        "UPDATE board_members SET claimed_task_id=? WHERE run_id=?",
        params![task, run],
    )?;
    Ok(())
}

pub fn claim_with_event(
    tx: &Transaction<'_>,
    task: &str,
    instance: &str,
    run: &str,
    self_selected: bool,
    at: i64,
) -> PResult<()> {
    claim(tx, task, instance, run, self_selected)?;
    let mut body = serde_json::json!({"instance_id":instance,"run_id":run});
    if self_selected {
        body["self_selected"] = serde_json::json!(true);
    }
    crate::repositories::events::append_tx(tx, "board.task_claimed", task, &body, at)
}

pub fn invite_member(
    tx: &Transaction<'_>,
    instance: &str,
    root: &str,
    task: &str,
    run: &str,
    at: i64,
) -> PResult<()> {
    let changed = tx.execute(
        "INSERT INTO board_members(instance_id,root_id,task_id,run_id,created_at,invitation_order)
         VALUES(?,?,?,?,?,(SELECT coalesce(max(invitation_order),0)+1 FROM board_members WHERE invitation_order IS NOT NULL))
         ON CONFLICT(instance_id,root_id) DO UPDATE SET task_id=excluded.task_id,run_id=excluded.run_id,
            created_at=excluded.created_at,invitation_order=excluded.invitation_order
         WHERE board_members.run_id IS NULL",
        params![instance,root,task,run,at],
    )?;
    if changed != 1 {
        return Err(fault(409, "board_agent_already_invited"));
    }
    Ok(())
}

pub fn replay(
    tx: &Transaction<'_>,
    scope: &str,
    key: &str,
    fingerprint: &str,
) -> PResult<Option<Value>> {
    let row: Option<(String, String)> = tx
        .query_row(
            "SELECT fingerprint,response FROM commands WHERE scope='board:' || ? AND key=?",
            params![scope, key],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    match row {
        Some((old, body)) if old == fingerprint => Ok(Some(serde_json::from_str(&body)?)),
        Some(_) => Err(fault(409, "idempotency_conflict")),
        None => Ok(None),
    }
}

pub fn receipt(
    tx: &Transaction<'_>,
    scope: &str,
    key: &str,
    fingerprint: &str,
    response: Value,
) -> PResult<Value> {
    tx.execute(
        "INSERT INTO commands(scope,key,fingerprint,response) VALUES('board:' || ?,?,?,?)",
        params![scope, key, fingerprint, response.to_string()],
    )?;
    Ok(response)
}

pub fn trace_credited(tx: &Transaction<'_>, run: &str) -> PResult<bool> {
    Ok(tx.query_row("SELECT EXISTS(SELECT 1 FROM events WHERE kind='board.trace_deposited' AND ledger_run_id=? AND json_extract(body,'$.reason')='accepted')",
        [run],|row|row.get(0))?)
}

pub fn restore_reviewed_result(
    tx: &Transaction<'_>,
    task: &str,
    run: &str,
    result: &Value,
) -> PResult<()> {
    tx.execute("UPDATE board_tasks SET state='completed',route_state='provisioned',run_id=?1,result=?2,
       (instance_id,finished_at)=(SELECT instance_id,finished_at FROM runs WHERE id=?1) WHERE id=?3",
        params![run,result.to_string(),task])?;
    Ok(())
}

pub fn clear_rework(tx: &Transaction<'_>, task: &str) -> PResult<()> {
    tx.execute(
        "UPDATE board_tasks SET rework_chain=0,rework_not_before=NULL WHERE id=?",
        [task],
    )?;
    Ok(())
}

pub fn reset_for_review(tx: &Transaction<'_>, task: &str) -> PResult<()> {
    tx.execute("UPDATE board_tasks SET state='pending',route_state='unassigned',instance_id=NULL,run_id=NULL,result=NULL,finished_at=NULL,error=NULL WHERE id=?",[task])?;
    Ok(())
}

pub fn set_result(tx: &Transaction<'_>, task: &str, report: Option<&str>) -> PResult<()> {
    tx.execute(
        "UPDATE board_tasks SET result=? WHERE id=?",
        params![report, task],
    )?;
    Ok(())
}

pub fn staged_count(tx: &Transaction<'_>, run: &str) -> PResult<usize> {
    Ok(tx.query_row(
        "SELECT count(*) FROM board_tasks WHERE source_run_id=?",
        [run],
        |row| row.get(0),
    )?)
}

pub fn activate_children(tx: &Transaction<'_>, task: &str, run: &str) -> PResult<usize> {
    let activated = tx.execute(
        "UPDATE board_tasks SET state='pending' WHERE source_run_id=? AND state='staged'",
        [run],
    )?;
    tx.execute("UPDATE board_tasks SET state='waiting' WHERE id=?", [task])?;
    Ok(activated)
}

pub fn requeue_failed(tx: &Transaction<'_>, task: &str) -> PResult<usize> {
    Ok(tx.query_row("UPDATE board_tasks SET state='pending',route_state='unassigned',instance_id=NULL,run_id=NULL,result=NULL,error=NULL,finished_at=NULL,retry_attempts=retry_attempts+1 WHERE id=? RETURNING retry_attempts",[task],|r|r.get(0))?)
}

pub fn cancel_staged(tx: &Transaction<'_>, run: &str, at: i64) -> PResult<()> {
    tx.execute("UPDATE board_tasks SET state='cancelled',error='source_run_failed',finished_at=? WHERE source_run_id=? AND state='staged'",params![at,run])?;
    Ok(())
}

pub fn resume_parent(tx: &Transaction<'_>, parent: &str) -> PResult<()> {
    tx.execute("UPDATE board_tasks SET state='pending',route_state='unassigned',instance_id=NULL,run_id=NULL WHERE id=?",[parent])?;
    Ok(())
}

pub struct SelfSelection<'a> {
    pub task: &'a str,
    pub agent: &'a str,
    pub run: &'a str,
    pub preset: &'a str,
    pub version: &'a str,
    pub input: &'a str,
    pub reason: &'a str,
    pub at: i64,
}

pub fn claim_self_selected(tx: &Transaction<'_>, selection: SelfSelection<'_>) -> PResult<()> {
    let SelfSelection {
        task,
        agent,
        run,
        preset,
        version,
        input,
        reason,
        at,
    } = selection;
    tx.execute(
        "INSERT INTO runs(id,instance_id,state,input,created_at) VALUES(?,?,'queued',?,?)",
        params![run, agent, input, at],
    )?;
    let changed=tx.execute("UPDATE board_tasks SET state='running',route_state='self-selected',instance_id=?,run_id=?,preset_name=?,preset_version=?,route_reason=? WHERE id=? AND state='pending' AND route_state='unassigned'",
        params![agent,run,preset,version,reason,task])?;
    if changed != 1 {
        tx.execute("DELETE FROM runs WHERE id=?", [run])?;
        return Err(fault(409, "board_task_already_claimed"));
    }
    tx.execute("UPDATE instances SET state='busy' WHERE id=?", [agent])?;
    Ok(())
}

pub fn coverage_retried(tx: &Transaction<'_>, root: &str, start: i64) -> PResult<bool> {
    Ok(tx.query_row("SELECT EXISTS(SELECT 1 FROM events WHERE subject=? AND seq>? AND kind='board.coverage_retry')",
        params![root,start],|row|row.get(0))?)
}
pub fn park_parent(tx: &Transaction<'_>, root: &str, run: &str) -> PResult<bool> {
    Ok(tx.execute(
        "UPDATE board_tasks SET state='waiting' WHERE id=? AND run_id=? AND state='running'",
        params![root, run],
    )? == 1)
}

pub fn reviewer_exists(tx: &Transaction<'_>, name: &str, version: &str) -> PResult<bool> {
    Ok(tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM presets WHERE name=? AND version=?)",
        params![name, version],
        |row| row.get(0),
    )?)
}

pub fn delivery_facts(tx: &Transaction<'_>, task: &str, run: &str) -> PResult<(bool, bool)> {
    Ok(tx.query_row("SELECT EXISTS(SELECT 1 FROM workspace_artifacts WHERE run_id=?2),EXISTS(SELECT 1 FROM board_tasks WHERE parent_id=?1)",
        params![task,run],|row|Ok((row.get(0)?,row.get(1)?)))?)
}

pub fn set_completion_kind(tx: &Transaction<'_>, task: &str, kind: &str) -> PResult<()> {
    tx.execute(
        "UPDATE board_tasks SET result=json_set(result,'$.completion_kind',?) WHERE id=?",
        params![kind, task],
    )?;
    Ok(())
}

pub fn latest_invitation(tx: &Transaction<'_>, task: &str, run: &str) -> PResult<bool> {
    Ok(tx.query_row("SELECT run_id=? FROM board_members WHERE task_id=? ORDER BY created_at DESC,invitation_order DESC LIMIT 1",
        params![run,task],|row|row.get(0))?)
}

pub fn release_invitation(tx: &Transaction<'_>, task: &str) -> PResult<()> {
    tx.execute(
        "UPDATE board_tasks SET route_state='unassigned' WHERE id=?",
        [task],
    )?;
    Ok(())
}

pub fn retry_invitation(tx: &Transaction<'_>, task: &str) -> PResult<usize> {
    Ok(tx.query_row("UPDATE board_tasks SET route_state='unassigned',retry_attempts=retry_attempts+1 WHERE id=? RETURNING retry_attempts",[task],|row|row.get(0))?)
}

pub fn finish_member(tx: &Transaction<'_>, agent: &str, run: &str) -> PResult<()> {
    tx.execute(
        "UPDATE fleets SET state='completed' WHERE id=(SELECT fleet_id FROM instances WHERE id=?)",
        [agent],
    )?;
    tx.execute("UPDATE board_members SET processed=1 WHERE run_id=?", [run])?;
    Ok(())
}

pub fn waiting_parents(tx: &Transaction<'_>) -> PResult<Vec<String>> {
    let mut statement =
        tx.prepare("SELECT id FROM board_tasks WHERE state='waiting' ORDER BY depth DESC")?;
    Ok(statement
        .query_map([], |row| row.get(0))?
        .collect::<Result<Vec<_>, _>>()?)
}

#[derive(PartialEq, Eq)]
pub struct ChildSettlementCounts {
    pub total: usize,
    pub completed: usize,
    pub failed: usize,
    pub required_failed: usize,
}

pub fn child_counts(tx: &Transaction<'_>, parent: &str) -> PResult<ChildSettlementCounts> {
    Ok(tx.query_row(
        "SELECT count(*), count(*) FILTER (WHERE state='completed'),
                count(*) FILTER (WHERE state IN ('failed','blocked','cancelled')),
                count(*) FILTER (WHERE required_for_parent=1 AND state IN ('failed','blocked','cancelled'))
         FROM board_tasks WHERE parent_id=?1 AND source_run_id=(SELECT run_id FROM board_tasks WHERE id=?1)",
        [parent],
        |row| Ok(ChildSettlementCounts {
            total: row.get(0)?, completed: row.get(1)?, failed: row.get(2)?, required_failed: row.get(3)?,
        }),
    )?)
}

pub struct ReviewRecord<'a> {
    pub task: &'a str,
    pub run: &'a str,
    pub decision: &'a str,
    pub feedback: &'a str,
    pub result: &'a Value,
    pub author: &'a str,
    pub at: i64,
}
pub fn record_review(tx: &Transaction<'_>, record: ReviewRecord<'_>) -> PResult<()> {
    let ReviewRecord {
        task,
        run,
        decision,
        feedback,
        result,
        author,
        at,
    } = record;
    let changed=tx.execute(
        "UPDATE runs SET review_task_id=?1,review_decision=?2,review_feedback=?3,review_result=?4,
            review_split_count=(SELECT count(*) FROM board_tasks WHERE parent_id=?1),
            review_author_kind=?5,review_created_at=?6,
            review_order=(SELECT coalesce(max(review_order),0)+1 FROM runs WHERE review_order IS NOT NULL)
         WHERE id=?7 AND (review_task_id IS NULL
            OR (review_task_id=?1 AND ?5='operator' AND review_decision<>?2))",
        params![task,decision,feedback,result.to_string(),author,at,run])?;
    if changed != 1 {
        return Err(fault(409, "board_result_already_reviewed"));
    }
    Ok(())
}

pub fn open_crowd(tx: &Transaction<'_>, root: &str) -> PResult<i64> {
    Ok(tx.query_row("SELECT count(*) FROM board_tasks WHERE root_id=? AND state IN ('pending','running','waiting','staged')",[root],|row|row.get(0))?)
}

pub fn current_turn(tx: &Transaction<'_>, root: &str) -> PResult<i64> {
    Ok(tx.query_row(
        "SELECT coalesce(max(seq),0) FROM events WHERE subject=? AND kind='task.input_received'",
        [root],
        |row| row.get(0),
    )?)
}
pub fn was_scheduled(tx: &Transaction<'_>, root: &str) -> PResult<bool> {
    Ok(tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM events WHERE subject=? AND kind='board.schedule_fired')",
        [root],
        |row| row.get(0),
    )?)
}
