//! SQL operations for board routing state.

use crate::PResult;
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde_json::Value;

const ROUTE_LEASE_MS: i64 = 35_000;

#[derive(Clone, Copy)]
pub struct RouteAttempt {
    pub number: u32,
    pub task_created_at: i64,
}

fn pending_route_tx(tx: &Transaction<'_>, task: &str) -> PResult<Option<(i64, Option<i64>)>> {
    Ok(tx.query_row(
        "SELECT created_at,routing_retry_at FROM board_tasks WHERE id=? AND state='pending' AND route_state='unassigned'",
        [task],
        |row| Ok((row.get(0)?, row.get(1)?)),
    ).optional()?)
}

fn active_runs_tx(tx: &Transaction<'_>) -> PResult<usize> {
    Ok(tx.query_row(
        "SELECT count(*) FROM board_members a JOIN runs r ON r.id=a.run_id
         WHERE r.state IN ('queued','running','waiting')",
        [],
        |row| row.get(0),
    )?)
}

pub(super) fn routing_inflight(connection: &Connection, at: i64) -> PResult<usize> {
    Ok(connection.query_row(
        "SELECT count(*) FROM board_tasks WHERE routing_state='routing' AND routing_retry_at>?
         AND state='pending' AND route_state='unassigned'",
        [at],
        |row| row.get(0),
    )?)
}

fn begin_tx(tx: &Transaction<'_>, task: &str, model: &Value, retry_at: i64) -> PResult<u32> {
    Ok(tx.query_row(
        "UPDATE board_tasks SET routing_order=coalesce(routing_order,
            (SELECT coalesce(max(routing_order),0)+1 FROM board_tasks)),
            routing_attempts=routing_attempts+1,routing_retry_at=?,
            routing_state='routing',routing_error=NULL,routing_model=? WHERE id=?
            RETURNING routing_attempts",
        params![retry_at, model.to_string(), task],
        |row| row.get(0),
    )?)
}

fn update_active_route(
    tx: &Transaction<'_>,
    task: &str,
    attempt: RouteAttempt,
    state: &str,
    retry_at: i64,
    at: i64,
) -> PResult<bool> {
    Ok(tx.execute(
        "UPDATE board_tasks SET routing_state=?,routing_retry_at=?
         WHERE id=? AND created_at=? AND routing_attempts=? AND routing_state='routing'
           AND state='pending' AND route_state='unassigned' AND routing_retry_at>?",
        params![
            state,
            retry_at,
            task,
            attempt.task_created_at,
            attempt.number,
            at
        ],
    )? == 1)
}

pub(super) fn accept_tx(
    tx: &Transaction<'_>,
    task: &str,
    attempt: RouteAttempt,
    at: i64,
) -> PResult<()> {
    if !update_active_route(tx, task, attempt, "routed", at, at)? {
        return Err(crate::fault(409, "board_route_attempt_lost"));
    }
    Ok(())
}

impl crate::Database {
    pub fn has_active_board_routes(&self, at: i64) -> PResult<bool> {
        let connection = self.lock()?;
        Ok(routing_inflight(&connection, at)? > 0)
    }

    pub fn begin_board_route(
        &self,
        task: &str,
        model: &Value,
        expected_created_at: Option<i64>,
        now: i64,
        max_workers: usize,
        max_instances: usize,
    ) -> PResult<Option<RouteAttempt>> {
        self.immediate_transaction(|tx| {
            if !crate::repositories::plugin_state::enabled(tx)? {
                return Ok(None);
            }
            let Some((created_at, retry)) = pending_route_tx(tx, task)? else {
                return Ok(None);
            };
            if expected_created_at.is_some_and(|expected| expected != created_at)
                || retry.is_some_and(|at| at > now)
            {
                return Ok(None);
            }
            if crate::repositories::board::cooled_at(tx, task)?.is_some_and(|at| at > now) {
                return Ok(None);
            }
            let active = active_runs_tx(tx)?;
            let routing = routing_inflight(tx, now)?;
            let quota = crate::repositories::fleets::quota_used(tx)?;
            if active + routing >= max_workers || quota + routing >= max_instances {
                return Ok(None);
            }
            let number = begin_tx(tx, task, model, now + ROUTE_LEASE_MS)?;
            crate::repositories::events::append_tx(tx, "board.routing_started", task, model, now)?;
            Ok(Some(RouteAttempt {
                number,
                task_created_at: created_at,
            }))
        })
    }

    pub fn renew_board_route(&self, task: &str, attempt: RouteAttempt, at: i64) -> PResult<bool> {
        self.immediate_transaction(|tx| {
            update_active_route(tx, task, attempt, "routing", at + ROUTE_LEASE_MS, at)
        })
    }

    pub fn defer_board_route(
        &self,
        task: &str,
        attempt: RouteAttempt,
        error: &str,
        reason: Option<&str>,
        delay: i64,
        at: i64,
    ) -> PResult<()> {
        self.immediate_transaction(|tx| {
            let changed = tx.execute(
                "UPDATE board_tasks SET routing_state='waiting',routing_error=?,routing_retry_at=?
                 WHERE id=? AND created_at=? AND routing_attempts=? AND routing_state='routing'
                   AND state='pending' AND route_state='unassigned'",
                params![
                    error,
                    at + delay,
                    task,
                    attempt.task_created_at,
                    attempt.number
                ],
            )?;
            if changed == 1 {
                crate::repositories::events::append_tx(
                    tx,
                    "board.routing_deferred",
                    task,
                    &serde_json::json!({"error":error,"reason":reason,"retry_after_ms":delay}),
                    at,
                )?;
            }
            Ok(())
        })
    }
}
