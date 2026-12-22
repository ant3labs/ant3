//! Atomic Board review commands.

use crate::{PResult, fault};
use rusqlite::Transaction;
use serde_json::{Value, json};

pub struct TraceCredit<'a> {
    pub root: &'a str,
    pub key: &'a str,
    pub kind: &'a str,
    pub amount: f64,
    pub reason: &'a str,
    pub source_run: &'a str,
    pub strength: f64,
}

pub struct Rework<'a> {
    pub task: &'a str,
    pub expected_chain: usize,
    pub next_chain: usize,
    pub not_before: i64,
    pub limit: usize,
}

pub struct BoardReviewCommand<'a> {
    pub task: &'a str,
    pub run: &'a str,
    pub decision: &'a str,
    pub feedback: &'a str,
    pub result: &'a Value,
    pub author: &'a str,
    pub accepting: bool,
    pub withdrawing_rejection: bool,
    pub collaboration: bool,
    pub trace: Option<TraceCredit<'a>>,
    pub rework: Option<Rework<'a>>,
    pub expected_state: &'a str,
    pub expected_run: Option<&'a str>,
    pub expected_result: &'a Value,
    pub scope: &'a str,
    pub key: &'a str,
    pub fingerprint: &'a str,
    pub at: i64,
}

fn trace_credited_tx(tx: &Transaction<'_>, run: &str) -> PResult<bool> {
    crate::repositories::board_transitions::trace_credited(tx, run)
}

fn apply_trace_credit(tx: &Transaction<'_>, credit: TraceCredit<'_>, at: i64) -> PResult<()> {
    let inserted = crate::repositories::events::append_ledger_tx(
        tx,
        "board.trace_deposited",
        credit.root,
        Some(credit.source_run),
        &json!({
            "key": credit.key,
            "kind": credit.kind,
            "amount": credit.amount,
            "strength": credit.strength,
            "reason": credit.reason,
            "source_run_id": credit.source_run
        }),
        at,
    )?;
    if inserted {
        crate::repositories::traces::upsert(
            tx,
            credit.root,
            credit.key,
            credit.kind,
            credit.strength,
            at,
        )?;
    }
    Ok(())
}

impl crate::Database {
    pub fn trace_credited(&self, run: &str) -> PResult<bool> {
        self.transaction(|tx| trace_credited_tx(tx, run))
    }

    pub fn apply_board_review(&self, command: BoardReviewCommand<'_>) -> PResult<Value> {
        self.immediate_transaction(|tx| {
            if let Some(value) = crate::repositories::board_transitions::replay(
                tx,
                command.scope,
                command.key,
                command.fingerprint,
            )? {
                return Ok(value);
            }
            let current = crate::repositories::board::task_base(tx, command.task)?
                .ok_or_else(|| fault(404, "board_task_not_found"))?;
            if current["state"] != command.expected_state
                || current["run_id"].as_str() != command.expected_run
                || current["result"] != *command.expected_result
            {
                return Err(fault(409, "board_review_result_changed"));
            }
            crate::repositories::board_transitions::record_review(
                tx,
                crate::repositories::board_transitions::ReviewRecord {
                    task: command.task,
                    run: command.run,
                    decision: command.decision,
                    feedback: command.feedback,
                    result: command.result,
                    author: command.author,
                    at: command.at,
                },
            )?;
            if command.accepting {
                if command.collaboration
                    && !trace_credited_tx(tx, command.run)?
                    && let Some(credit) = command.trace
                {
                    apply_trace_credit(tx, credit, command.at)?;
                }
                if command.withdrawing_rejection {
                    crate::repositories::board_transitions::restore_reviewed_result(
                        tx,
                        command.task,
                        command.run,
                        command.result,
                    )?;
                }
                crate::repositories::board_transitions::clear_rework(tx, command.task)?;
            } else {
                let rework = command
                    .rework
                    .ok_or_else(|| fault(500, "board_rework_command_missing"))?;
                let current_chain = crate::repositories::board::task_rework_state(tx, rework.task)?;
                if current_chain != rework.expected_chain {
                    return Err(fault(409, "board_rework_state_changed"));
                }
                if rework.next_chain > rework.limit {
                    return Err(fault(409, "rework_chain_exhausted"));
                }
                crate::repositories::board::set_rework_state(
                    tx,
                    rework.task,
                    rework.next_chain,
                    rework.not_before,
                )?;
                crate::repositories::events::append_tx(
                    tx,
                    "board.rework_cooldown",
                    rework.task,
                    &json!({
                        "chain": rework.next_chain,
                        "cooldown_ms": rework.not_before.saturating_sub(command.at),
                        "limit": rework.limit
                    }),
                    command.at,
                )?;
                crate::repositories::board_transitions::reset_for_review(tx, command.task)?;
            }
            crate::repositories::events::append_tx(
                tx,
                "board.task_reviewed",
                command.task,
                &json!({
                    "run_id": command.run,
                    "decision": command.decision,
                    "feedback": command.feedback,
                    "author_kind": command.author
                }),
                command.at,
            )?;
            crate::repositories::board_transitions::receipt(
                tx,
                command.scope,
                command.key,
                command.fingerprint,
                json!({"id": command.task}),
            )
        })
    }
}
