//! SQL operations for board routing state.

use crate::PResult;
use rusqlite::{OptionalExtension, Transaction, params};
use serde_json::Value;

pub fn pending_route_tx(tx: &Transaction<'_>, task: &str) -> PResult<Option<Option<i64>>> {
    Ok(tx.query_row(
        "SELECT routing_retry_at FROM board_tasks WHERE id=? AND state='pending' AND route_state='unassigned'",
        [task],
        |row| row.get(0),
    ).optional()?)
}

pub fn active_runs_tx(tx: &Transaction<'_>) -> PResult<usize> {
    Ok(tx.query_row(
        "SELECT count(*) FROM board_members a JOIN runs r ON r.id=a.run_id
         WHERE r.state IN ('queued','running','waiting')",
        [],
        |row| row.get(0),
    )?)
}

pub fn routing_inflight_tx(tx: &Transaction<'_>, at: i64) -> PResult<usize> {
    Ok(tx.query_row(
        "SELECT count(*) FROM board_tasks WHERE routing_state='routing' AND routing_retry_at>?",
        [at],
        |row| row.get(0),
    )?)
}

pub fn begin_tx(tx: &Transaction<'_>, task: &str, model: &Value, retry_at: i64) -> PResult<u32> {
    tx.execute(
        "UPDATE board_tasks SET routing_order=coalesce(routing_order,
            (SELECT coalesce(max(routing_order),0)+1 FROM board_tasks)),
            routing_attempts=routing_attempts+1,routing_retry_at=?,
            routing_state='routing',routing_error=NULL,routing_model=? WHERE id=?",
        params![retry_at, model.to_string(), task],
    )?;
    Ok(tx.query_row(
        "SELECT routing_attempts FROM board_tasks WHERE id=?",
        [task],
        |row| row.get(0),
    )?)
}

pub fn renew_tx(tx: &Transaction<'_>, task: &str, attempt: u32, retry_at: i64) -> PResult<bool> {
    Ok(tx.execute(
        "UPDATE board_tasks SET routing_retry_at=?
         WHERE id=? AND routing_attempts=? AND routing_state='routing'
           AND state='pending' AND route_state='unassigned'",
        params![retry_at, task, attempt],
    )? == 1)
}

pub fn finish_tx(
    tx: &Transaction<'_>,
    task: &str,
    attempt: u32,
    state: &str,
    error: Option<&str>,
    retry_at: i64,
) -> PResult<bool> {
    Ok(tx.execute(
        "UPDATE board_tasks SET routing_state=?,routing_error=?,routing_retry_at=?
         WHERE id=? AND routing_attempts=? AND routing_state='routing'",
        params![state, error, retry_at, task, attempt],
    )? == 1)
}

impl crate::Database {
    pub fn begin_board_route(
        &self,
        task: &str,
        model: &Value,
        now: i64,
        retry_at: i64,
        max_workers: usize,
        max_instances: usize,
    ) -> PResult<Option<u32>> {
        self.immediate_transaction(|tx| {
            if !crate::repositories::plugin_state::enabled(tx)? {
                return Ok(None);
            }
            let Some(retry) = pending_route_tx(tx, task)? else {
                return Ok(None);
            };
            if retry.is_some_and(|at| at > now) {
                return Ok(None);
            }
            if crate::repositories::board::cooled_at(tx, task)?.is_some_and(|at| at > now) {
                return Ok(None);
            }
            let active = active_runs_tx(tx)?;
            let routing = routing_inflight_tx(tx, now)?;
            let quota = crate::repositories::fleets::quota_used(tx)?;
            if active + routing >= max_workers || quota + routing >= max_instances {
                return Ok(None);
            }
            let attempt = begin_tx(tx, task, model, retry_at)?;
            crate::repositories::events::append_tx(
                tx,
                "board.routing_started",
                task,
                model,
                now,
            )?;
            Ok(Some(attempt))
        })
    }

    pub fn renew_board_route(&self, task: &str, attempt: u32, retry_at: i64) -> PResult<bool> {
        self.immediate_transaction(|tx| renew_tx(tx, task, attempt, retry_at))
    }

    #[allow(clippy::too_many_arguments)]
    pub fn finish_board_route(
        &self,
        task: &str,
        attempt: u32,
        state: &str,
        error: Option<&str>,
        retry_at: i64,
        reason: Option<&str>,
        delay: i64,
        at: i64,
    ) -> PResult<()> {
        self.immediate_transaction(|tx| {
            if finish_tx(tx, task, attempt, state, error, retry_at)?
                && let Some(code) = error
            {
                crate::repositories::events::append_tx(
                    tx,
                    "board.routing_deferred",
                    task,
                    &serde_json::json!({"error":code,"reason":reason,"retry_after_ms":delay}),
                    at,
                )?;
            }
            Ok(())
        })
    }
}
