//! Typed read and write boundaries for Board settlement.
//!
//! Platform computes orchestration decisions. This repository owns the
//! transaction that applies the resulting state mutations and events.
use crate::{PResult, now};
use rusqlite::{OptionalExtension, Transaction, params};
use serde_json::Value;

pub use super::board::UnprocessedMember;

/// A read fence for an entire settlement batch, including its side effects.
pub struct TaskSettlementVersion<'a>(&'a Value);

impl<'a> TaskSettlementVersion<'a> {
    pub fn observed(task: &'a Value) -> Self {
        Self(task)
    }

    fn matches(&self, tx: &Transaction<'_>) -> PResult<bool> {
        let id = self.0["id"].as_str().unwrap_or_default();
        let Some(current) = super::board::task_base(tx, id)? else {
            return Ok(false);
        };
        Ok([
            "created_at",
            "state",
            "run_id",
            "route_state",
            "finished_at",
            "error",
            "result",
        ]
        .into_iter()
        .all(|key| current[key] == self.0[key]))
    }
}

pub struct MemberSettlement<'a> {
    pub member: &'a UnprocessedMember,
    pub claimed: Option<TaskSettlementVersion<'a>>,
    pub target: TaskSettlementVersion<'a>,
    pub latest_invitation: bool,
    pub interrupted_root: Option<(&'a str, i64)>,
}

pub struct SettlementFollowup {
    pub run: String,
    pub task: String,
    pub preset_name: String,
    pub preset_version: String,
    pub energy: i64,
    pub worker_reviewer: bool,
    pub soldier_reviewer: bool,
}

pub struct FailedSwarm {
    pub error: String,
    pub partial_report: Option<String>,
}

pub enum BoardMutation {
    SetResult {
        task: String,
        report: Option<String>,
    },
    Settle {
        task: String,
        state: String,
        error: Option<String>,
    },
    ActivateChildren {
        task: String,
        run: String,
    },
    SetCompletionKind {
        task: String,
        kind: String,
    },
    RequeueFailed {
        task: String,
        run: String,
        reason: String,
    },
    CancelStaged {
        run: String,
    },
    ReleaseInvitation {
        task: String,
    },
    RetryInvitation {
        task: String,
        run: String,
    },
    RelayProgress {
        parent: String,
        child: String,
        message: String,
        max_bytes: usize,
    },
    QueueAudit(SettlementFollowup),
    RefundEnergy {
        root: String,
        run: String,
        kind: String,
        amount: i64,
    },
    RecordOutcome {
        preset_name: String,
        preset_version: String,
        success: Option<bool>,
        energy: i64,
    },
    Trace {
        root: String,
        key: String,
        kind: String,
        amount: f64,
        strength: f64,
        reason: String,
        run: Option<String>,
    },
    WorkshopSignal {
        root: String,
        run: String,
        kind: String,
        data: Value,
    },
    CancelDescendants {
        root: String,
        reason: String,
        unknown_cost: i64,
    },
    ParkParent {
        root: String,
        run: String,
        settled: usize,
        open: usize,
        wait_for_all: bool,
    },
    WakeSwarm {
        root: String,
        cycle: i64,
        wait_seq: i64,
        settled: usize,
        open: usize,
        failed: Option<FailedSwarm>,
    },
    ResumeParent {
        parent: String,
        completed_children: usize,
    },
    Event {
        kind: String,
        subject: String,
        body: Value,
    },
    DrainInstance {
        agent: String,
    },
}

fn apply(tx: &Transaction<'_>, mutation: BoardMutation) -> PResult<()> {
    match mutation {
        BoardMutation::SetResult { task, report } => {
            super::board_transitions::set_result(tx, &task, report.as_deref())?;
        }
        BoardMutation::Settle { task, state, error } => {
            let previous = super::board::task_base(tx, &task)?;
            if previous.as_ref().is_some_and(|value| {
                value["state"] == state && value["error"].as_str() == error.as_deref()
            }) {
                return Ok(());
            }
            super::board_transitions::settle(tx, &task, &state, error.as_deref(), now())?;
            if let Some(previous) = previous {
                let partial = &previous["result"];
                super::events::append_tx(
                    tx,
                    "board.task_settled",
                    &task,
                    &serde_json::json!({"state":state,"error":error,"run_id":previous["run_id"],
                        "partial_delivery":partial["partial_delivery"].is_object(),
                        "partial_output":partial_output(partial)}),
                    now(),
                )?;
            }
        }
        BoardMutation::ActivateChildren { task, run } => {
            let count = super::board_transitions::activate_children(tx, &task, &run)?;
            super::events::append_tx(
                tx,
                "board.children_activated",
                &task,
                &serde_json::json!({"source_run_id":run,"count":count}),
                now(),
            )?;
        }
        BoardMutation::SetCompletionKind { task, kind } => {
            super::board_transitions::set_completion_kind(tx, &task, &kind)?;
        }
        BoardMutation::RequeueFailed { task, run, reason } => {
            let attempts = super::board_transitions::requeue_failed(tx, &task)?;
            super::events::append_tx(
                tx,
                "board.task_requeued",
                &task,
                &serde_json::json!({"attempt":attempts,"previous_run_id":run,"reason":reason}),
                now(),
            )?;
        }
        BoardMutation::CancelStaged { run } => {
            super::board_transitions::cancel_staged(tx, &run, now())?;
        }
        BoardMutation::ReleaseInvitation { task } => {
            super::board_transitions::release_invitation(tx, &task)?;
        }
        BoardMutation::RetryInvitation { task, run } => {
            let attempts = super::board_transitions::retry_invitation(tx, &task)?;
            super::events::append_tx(
                tx,
                "board.task_requeued",
                &task,
                &serde_json::json!({"attempt":attempts,"previous_run_id":run,"reason":"board_agent_did_not_claim"}),
                now(),
            )?;
        }
        BoardMutation::RelayProgress {
            parent,
            child,
            message,
            max_bytes,
        } => {
            relay_progress_tx(tx, &parent, &child, &message, max_bytes, now())?;
        }
        BoardMutation::QueueAudit(followup) => {
            tx.execute(
                "INSERT INTO board_settlement_followups(run_id,task_id,preset_name,preset_version,energy,worker_reviewer,soldier_reviewer) VALUES(?,?,?,?,?,?,?)",
                params![followup.run, followup.task, followup.preset_name, followup.preset_version,
                    followup.energy, followup.worker_reviewer, followup.soldier_reviewer],
            )?;
        }
        BoardMutation::RefundEnergy {
            root,
            run,
            kind,
            amount,
        } => {
            super::energy::add_refunded(tx, &root, amount)?;
            let (budget, reserved, spent, refunded) = super::energy::balance(tx, &root)?;
            if !super::events::append_ledger_tx(
                tx,
                "board.energy_posted",
                &root,
                Some(&run),
                &serde_json::json!({"run_id":run,"kind":kind,"amount":amount,"available":budget + refunded - spent - reserved}),
                now(),
            )? {
                return Err(crate::fault(409, "energy_already_settled"));
            }
        }
        BoardMutation::RecordOutcome {
            preset_name,
            preset_version,
            success,
            energy,
        } => {
            let (successes, failures) = match success {
                Some(true) => (1, 0),
                Some(false) => (0, 1),
                None => (0, 0),
            };
            super::experience::record(
                tx,
                &preset_name,
                &preset_version,
                successes,
                failures,
                energy.max(0),
            )?;
        }
        BoardMutation::Trace {
            root,
            key,
            kind,
            amount,
            strength,
            reason,
            run,
        } => {
            if super::events::append_ledger_tx(
                tx,
                "board.trace_deposited",
                &root,
                run.as_deref(),
                &serde_json::json!({"key":key,"kind":kind,"amount":amount,"strength":strength,"reason":reason,"source_run_id":run}),
                now(),
            )? {
                super::traces::upsert(tx, &root, &key, &kind, strength, now())?;
            }
        }
        BoardMutation::WorkshopSignal {
            root,
            run,
            kind,
            data,
        } => {
            super::board_workshop::signal_tx(tx, &root, &run, &kind, &data, now())?;
        }
        BoardMutation::CancelDescendants {
            root,
            reason,
            unknown_cost,
        } => {
            super::board_transitions::cancel_descendants(tx, &root, &reason, now(), unknown_cost)?;
        }
        BoardMutation::ParkParent {
            root,
            run,
            settled,
            open,
            wait_for_all,
        } => {
            if super::board_transitions::park_parent(tx, &root, &run)? {
                super::events::append_tx(
                    tx,
                    "board.swarm_wait",
                    &root,
                    &serde_json::json!({"source_run_id":run,"settled":settled,"open":open,"wait_for_all":wait_for_all}),
                    now(),
                )?;
            }
        }
        BoardMutation::WakeSwarm {
            root,
            cycle,
            wait_seq,
            settled,
            open,
            failed,
        } => {
            let Some(wait) = super::board_workshop::swarm_wait(tx, &root, cycle)? else {
                return Ok(());
            };
            if super::board_workshop::cycle(tx, &root)? != cycle
                || wait.seq != wait_seq
                || wait.wait_for_all != failed.is_some()
            {
                return Ok(());
            }
            if let Some(failure) = failed {
                if super::board_workshop::gaps(tx, &root, cycle)?.iter().any(
                    |(_, _, _, state, _, _)| {
                        matches!(state.as_str(), "pending" | "running" | "waiting")
                    },
                ) {
                    return Ok(());
                }
                let mut output = None;
                if let Some(report) = &failure.partial_report {
                    super::board_transitions::set_result(tx, &root, Some(report))?;
                    output = partial_output(&serde_json::from_str(report)?);
                }
                super::board_transitions::settle(tx, &root, "failed", Some(&failure.error), now())?;
                super::events::append_tx(
                    tx,
                    "board.task_settled",
                    &root,
                    &serde_json::json!({"state":"failed","error":failure.error,
                        "partial_delivery":failure.partial_report.is_some(),"partial_output":output}),
                    now(),
                )?;
                return Ok(());
            }
            super::board_transitions::resume_parent(tx, &root)?;
            super::events::append_tx(
                tx,
                "board.continuation_ready",
                &root,
                &serde_json::json!({"completed_children":settled}),
                now(),
            )?;
            super::events::append_tx(
                tx,
                "board.swarm_ready",
                &root,
                &serde_json::json!({"wait_seq":wait_seq,"settled":settled,"open":open}),
                now(),
            )?;
        }
        BoardMutation::ResumeParent {
            parent,
            completed_children,
        } => {
            super::board_transitions::resume_parent(tx, &parent)?;
            super::events::append_tx(
                tx,
                "board.continuation_ready",
                &parent,
                &serde_json::json!({"completed_children":completed_children}),
                now(),
            )?;
        }
        BoardMutation::Event {
            kind,
            subject,
            body,
        } => {
            super::events::append_tx(tx, &kind, &subject, &body, now())?;
        }
        BoardMutation::DrainInstance { agent } => {
            super::lifecycle::drain_tx(tx, &agent, false, now())?;
        }
    }
    Ok(())
}

fn partial_output(report: &Value) -> Option<String> {
    report["partial_delivery"].is_object().then(|| {
        report["output"]
            .as_str()
            .unwrap_or_default()
            .chars()
            .take(1200)
            .collect()
    })
}

fn interruption_checkpoint(tx: &Transaction<'_>, root: &str, run: &str) -> PResult<Option<i64>> {
    let ready: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM board_tasks WHERE id=?1 AND run_id=?2 AND state='running')
         AND NOT EXISTS(
            SELECT 1 FROM board_tasks t
            JOIN board_members m ON m.claimed_task_id=t.id AND m.run_id=t.run_id
            JOIN runs r ON r.id=m.run_id
            WHERE t.root_id=?1 AND t.id<>?1 AND t.state='running'
              AND m.processed=0 AND r.state='completed'
        )",
        [root, run],
        |row| row.get(0),
    )?;
    if !ready {
        return Ok(None);
    }
    Ok(Some(tx.query_row(
        "SELECT coalesce(max(e.seq),0) FROM board_tasks t
         JOIN events e ON e.subject=t.id AND e.kind='board.task_settled'
         WHERE t.root_id=?1",
        [root],
        |row| row.get(0),
    )?))
}

impl crate::Database {
    pub fn board_unprocessed_members(&self) -> PResult<Vec<UnprocessedMember>> {
        self.transaction(super::board::unprocessed_members)
    }

    pub fn board_settle_waiting_swarm(
        &self,
        expected: TaskSettlementVersion<'_>,
        mutations: Vec<BoardMutation>,
    ) -> PResult<()> {
        self.immediate_transaction(|tx| {
            if expected.0["state"] != "waiting" || !expected.matches(tx)? {
                return Ok(());
            }
            for mutation in mutations {
                apply(tx, mutation)?;
            }
            Ok(())
        })
    }

    pub fn board_interruption_checkpoint(&self, root: &str, run: &str) -> PResult<Option<i64>> {
        self.transaction(|tx| interruption_checkpoint(tx, root, run))
    }

    pub fn board_settle_member(
        &self,
        expected: MemberSettlement<'_>,
        mutations: Vec<BoardMutation>,
    ) -> PResult<()> {
        self.immediate_transaction(|tx| {
            let member = expected.member;
            let current: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM board_members m JOIN runs r ON r.id=m.run_id
                 WHERE m.run_id=?1 AND m.instance_id=?2 AND m.task_id=?3 AND m.claimed_task_id IS ?4
                   AND m.processed=0 AND r.state=?5 AND r.report IS ?6)",
                params![
                    member.run,
                    member.instance,
                    member.task,
                    member.claimed,
                    member.state,
                    member.report
                ],
                |row| row.get(0),
            )?;
            if !current || !expected.target.matches(tx)? {
                return Ok(());
            }
            if let Some(claimed) = expected.claimed
                && !claimed.matches(tx)?
            {
                return Ok(());
            }
            if super::board_transitions::latest_invitation(tx, &member.task, &member.run)?
                != expected.latest_invitation
            {
                return Ok(());
            }
            if let Some((root, checkpoint)) = expected.interrupted_root
                && interruption_checkpoint(tx, root, &member.run)? != Some(checkpoint)
            {
                return Ok(());
            }
            for mutation in mutations {
                apply(tx, mutation)?;
            }
            super::board_transitions::finish_member(tx, &member.instance, &member.run)
        })
    }

    pub fn board_settle_waiting_parent(
        &self,
        expected: TaskSettlementVersion<'_>,
        children: super::board_transitions::ChildSettlementCounts,
        mutations: Vec<BoardMutation>,
    ) -> PResult<()> {
        self.immediate_transaction(|tx| {
            let task = expected.0;
            let parent = task["id"].as_str().unwrap_or_default();
            if task["state"] != "waiting"
                || !expected.matches(tx)?
                || super::board_transitions::child_counts(tx, parent)? != children
            {
                return Ok(());
            }
            for mutation in mutations {
                apply(tx, mutation)?;
            }
            Ok(())
        })
    }

    pub fn board_settlement_followups(&self) -> PResult<Vec<SettlementFollowup>> {
        self.transaction(|tx| {
            let mut query = tx.prepare(
                "SELECT run_id,task_id,preset_name,preset_version,energy,worker_reviewer,soldier_reviewer
                 FROM board_settlement_followups ORDER BY rowid",
            )?;
            Ok(query.query_map([], |row| Ok(SettlementFollowup {
                run: row.get(0)?,
                task: row.get(1)?,
                preset_name: row.get(2)?,
                preset_version: row.get(3)?,
                energy: row.get(4)?,
                worker_reviewer: row.get(5)?,
                soldier_reviewer: row.get(6)?,
            }))?.collect::<Result<_, _>>()?)
        })
    }

    pub fn board_finish_settlement(
        &self,
        followup: SettlementFollowup,
        observed: TaskSettlementVersion<'_>,
        audit: Option<super::audit::AuditStartCommand>,
    ) -> PResult<()> {
        self.immediate_transaction(|tx| {
            let pending = tx
                .query_row(
                    "SELECT 1 FROM board_settlement_followups WHERE run_id=?",
                    [&followup.run],
                    |_| Ok(()),
                )
                .optional()?
                .is_some();
            if !pending || !observed.matches(tx)? {
                return Ok(());
            }
            let mut awaiting_review = false;
            if let Some(audit) = audit {
                super::audit::start_audit(tx, audit)?;
                awaiting_review = true;
            }
            apply(
                tx,
                BoardMutation::RecordOutcome {
                    preset_name: followup.preset_name,
                    preset_version: followup.preset_version,
                    energy: followup.energy,
                    success: (!awaiting_review).then_some(true),
                },
            )?;
            tx.execute(
                "DELETE FROM board_settlement_followups WHERE run_id=?",
                [&followup.run],
            )?;
            Ok(())
        })
    }

    pub fn board_staged_count(&self, run: &str) -> PResult<usize> {
        self.transaction(|tx| super::board_transitions::staged_count(tx, run))
    }

    pub fn board_delivery_facts(&self, task: &str, run: &str) -> PResult<(bool, bool)> {
        self.transaction(|tx| super::board_transitions::delivery_facts(tx, task, run))
    }

    pub fn board_settled_cost(&self, run: &str) -> PResult<Option<i64>> {
        self.transaction(|tx| super::energy::settled_cost(tx, run))
    }

    pub fn board_latest_invitation(&self, task: &str, run: &str) -> PResult<bool> {
        self.transaction(|tx| super::board_transitions::latest_invitation(tx, task, run))
    }

    pub fn board_waiting_parents(&self) -> PResult<Vec<String>> {
        self.transaction(super::board_transitions::waiting_parents)
    }

    /// Detect root tasks that are waiting with no executable work left:
    /// no active Run in the tree, no non-terminal descendant, and no paused
    /// Run awaiting external input. Such roots are marked explicitly blocked
    /// with `board_root_stalled` and emitted once instead of waiting forever.
    pub fn settle_stalled_roots(&self, at: i64) -> PResult<Vec<Value>> {
        self.immediate_transaction(|tx| {
            let roots = {
                let mut statement = tx.prepare(
                    "SELECT t.id,t.title FROM board_tasks t
                     WHERE t.parent_id IS NULL AND t.state='waiting'
                       AND NOT EXISTS (
                         SELECT 1 FROM runs r
                         WHERE r.id IN (
                           SELECT run_id FROM board_members WHERE root_id=t.id AND run_id IS NOT NULL
                           UNION
                           SELECT run_id FROM board_tasks WHERE root_id=t.id AND run_id IS NOT NULL
                         )
                           AND r.state IN ('queued','running','waiting')
                       )
                       AND NOT EXISTS (
                         SELECT 1 FROM run_pauses p
                         JOIN board_members m ON m.run_id=p.run_id
                         WHERE m.root_id=t.id
                       )
                       AND NOT EXISTS (
                         SELECT 1 FROM board_tasks c
                         WHERE c.root_id=t.id AND c.id<>t.id
                           AND c.state NOT IN ('completed','failed','blocked','cancelled','interrupted')
                       )
                     ORDER BY t.created_at,t.rowid LIMIT 32",
                )?;
                statement
                    .query_map([], |row| {
                        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
                    })?
                    .collect::<Result<Vec<_>, _>>()?
            };
            let mut stalled = Vec::with_capacity(roots.len());
            for (root, title) in roots {
                super::board_transitions::settle(
                    tx,
                    &root,
                    "blocked",
                    Some("board_root_stalled"),
                    at,
                )?;
                super::events::append_tx(
                    tx,
                    "board.task_settled",
                    &root,
                    &serde_json::json!({"state":"blocked","error":"board_root_stalled"}),
                    at,
                )?;
                super::events::append_tx(
                    tx,
                    "board.root_stalled",
                    &root,
                    &serde_json::json!({"reason":"no_active_run_no_wake_or_question","title":title}),
                    at,
                )?;
                stalled.push(serde_json::json!({"task_id":root,"title":title}));
            }
            Ok(stalled)
        })
    }

    pub fn board_child_counts(
        &self,
        parent: &str,
    ) -> PResult<super::board_transitions::ChildSettlementCounts> {
        self.transaction(|tx| super::board_transitions::child_counts(tx, parent))
    }

    pub fn board_rework_round(&self, task: &str, cooldown_ms: i64, limit: usize) -> PResult<bool> {
        self.immediate_transaction(|tx| {
            let chain = super::board::task_rework_state(tx, task)? + 1;
            super::board::set_rework_state(tx, task, chain, crate::now() + cooldown_ms)?;
            super::events::append_tx(
                tx,
                "board.rework_cooldown",
                task,
                &serde_json::json!({"chain":chain,"cooldown_ms":cooldown_ms,"limit":limit}),
                crate::now(),
            )?;
            Ok(chain > limit)
        })
    }

    pub fn board_trace_agent_keys(&self, run: &str) -> PResult<Vec<String>> {
        self.transaction(|tx| super::traces::agent_keys(tx, run))
    }

    pub fn board_opportunities_active(&self, root: &str, cycle: i64) -> PResult<bool> {
        self.transaction(|tx| super::board_workshop::opportunities_active(tx, root, cycle))
    }

    pub fn board_coverage_retried(&self, root: &str, cycle: i64) -> PResult<bool> {
        self.transaction(|tx| super::board_transitions::coverage_retried(tx, root, cycle))
    }

    pub fn board_gap_views(&self, root: &str, cycle: i64) -> PResult<Vec<Value>> {
        self.transaction(|tx| super::board_workshop::gap_views(tx, root, cycle))
    }

    pub fn board_swarm_wait(
        &self,
        root: &str,
        cycle: i64,
    ) -> PResult<Option<super::board_workshop::SwarmWait>> {
        self.transaction(|tx| super::board_workshop::swarm_wait(tx, root, cycle))
    }

    pub fn board_workshop_changed(&self, root: &str, seq: i64) -> PResult<bool> {
        self.transaction(|tx| super::board_workshop::workshop_changed(tx, root, seq))
    }

    pub fn board_workshop_closing(&self, root: &str, cycle: i64) -> PResult<bool> {
        self.transaction(|tx| super::board_workshop::closing(tx, root, cycle))
    }

    pub fn relay_board_progress(
        &self,
        parent: &str,
        child: &str,
        message: &str,
        max_bytes: usize,
        at: i64,
    ) -> PResult<()> {
        self.immediate_transaction(|tx| {
            relay_progress_tx(tx, parent, child, message, max_bytes, at)
        })
    }
}

fn relay_progress_tx(
    tx: &Transaction<'_>,
    parent: &str,
    child: &str,
    message: &str,
    max_bytes: usize,
    at: i64,
) -> PResult<()> {
    let owner = super::board::progress_owner(tx, parent)?;
    let Some((run, ancestor)) = owner else {
        return Ok(());
    };
    let mut summary = if super::board_workshop::opportunities_active(
        tx,
        parent,
        super::board_workshop::cycle(tx, parent)?,
    )? {
        let (done, total) = super::board::workshop_progress_counts(
            tx,
            parent,
            super::board_workshop::cycle(tx, parent)?,
        )?;
        format!("集群已完成 {done}/{total} · {message}")
    } else {
        let (done, total) = super::board::child_progress_counts(tx, parent, &run)?;
        format!("子任务已完成 {done}/{total} · {message}")
    };
    summary.truncate(summary.floor_char_boundary(max_bytes));
    if super::board::update_progress(tx, parent, &run, &summary, at)? {
        super::events::append_tx(
            tx,
            "board.progress_updated",
            parent,
            &serde_json::json!({"run_id":run,"child_task_id":child,"message":summary,"updated_at":at}),
            at,
        )?;
        if let Some(ancestor) = ancestor {
            relay_progress_tx(tx, &ancestor, parent, &summary, max_bytes, at)?;
        }
    }
    Ok(())
}
