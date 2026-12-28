//! Per-Run cumulative usage and stall detection.

use crate::PResult;
use rusqlite::{OptionalExtension as _, Transaction, params};
use serde_json::json;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RunUsage {
    pub rounds: u64,
    pub tool_calls: u64,
    pub tokens: u64,
    pub soft_notified: bool,
    pub started_at: Option<i64>,
}

fn usage_tx(tx: &Transaction<'_>, run: &str) -> PResult<Option<RunUsage>> {
    Ok(tx
        .query_row(
            "SELECT coalesce(u.rounds,0),coalesce(u.tool_calls,0),coalesce(u.tokens,0),
                    coalesce(u.soft_notified,0),r.started_at
             FROM runs r LEFT JOIN run_usage u ON u.run_id=r.id WHERE r.id=?",
            [run],
            |row| {
                Ok(RunUsage {
                    rounds: row.get::<_, i64>(0)? as u64,
                    tool_calls: row.get::<_, i64>(1)? as u64,
                    tokens: row.get::<_, i64>(2)? as u64,
                    soft_notified: row.get::<_, i64>(3)? != 0,
                    started_at: row.get(4)?,
                })
            },
        )
        .optional()?)
}

impl crate::Database {
    pub fn run_usage(&self, run: &str) -> PResult<RunUsage> {
        self.transaction(|tx| usage_tx(tx, run))?
            .ok_or_else(|| crate::fault(404, "run_not_found"))
    }

    pub fn bump_run_round(&self, run: &str, at: i64) -> PResult<RunUsage> {
        self.immediate_transaction(|tx| {
            tx.execute(
                "INSERT INTO run_usage(run_id,rounds,updated_at) VALUES(?1,1,?2)
                 ON CONFLICT(run_id) DO UPDATE SET rounds=rounds+1,updated_at=excluded.updated_at",
                params![run, at],
            )?;
            Ok(usage_tx(tx, run)?.unwrap_or_default())
        })
    }

    pub fn bump_run_tool_call(&self, run: &str, at: i64) -> PResult<RunUsage> {
        self.immediate_transaction(|tx| {
            tx.execute(
                "INSERT INTO run_usage(run_id,tool_calls,updated_at) VALUES(?1,1,?2)
                 ON CONFLICT(run_id) DO UPDATE SET tool_calls=tool_calls+1,updated_at=excluded.updated_at",
                params![run, at],
            )?;
            Ok(usage_tx(tx, run)?.unwrap_or_default())
        })
    }

    pub fn bump_run_tokens(&self, run: &str, tokens: u64, at: i64) -> PResult<RunUsage> {
        self.immediate_transaction(|tx| {
            tx.execute(
                "INSERT INTO run_usage(run_id,tokens,updated_at) VALUES(?1,?3,?2)
                 ON CONFLICT(run_id) DO UPDATE SET tokens=tokens+excluded.tokens,updated_at=excluded.updated_at",
                params![run, at, tokens.min(i64::MAX as u64) as i64],
            )?;
            Ok(usage_tx(tx, run)?.unwrap_or_default())
        })
    }

    /// Mark the one-time soft budget crossing. When `pause` is true, an active
    /// Run also receives a `budget_soft` pause so the Worker stops at a
    /// checkpoint instead of silently continuing past the warning line.
    pub fn mark_run_soft_notified(&self, run: &str, at: i64, pause: bool) -> PResult<bool> {
        self.immediate_transaction(|tx| {
            let already: Option<i64> = tx
                .query_row(
                    "SELECT soft_notified FROM run_usage WHERE run_id=?",
                    [run],
                    |row| row.get(0),
                )
                .optional()?;
            if already == Some(1) {
                return Ok(false);
            }
            tx.execute(
                "INSERT INTO run_usage(run_id,soft_notified,updated_at) VALUES(?1,1,?2)
                 ON CONFLICT(run_id) DO UPDATE SET soft_notified=1,updated_at=excluded.updated_at",
                params![run, at],
            )?;
            if pause {
                tx.execute(
                    "INSERT OR IGNORE INTO run_pauses(run_id,reason)
                     SELECT id,'budget_soft' FROM runs
                     WHERE id=? AND state='running' AND cancel_requested=0",
                    [run],
                )?;
            }
            Ok(true)
        })
    }

    pub fn mark_stalled_runs(&self, now: i64, timeout_ms: i64) -> PResult<usize> {
        if timeout_ms <= 0 {
            return Ok(0);
        }
        let cutoff = now.saturating_sub(timeout_ms);
        self.immediate_transaction(|tx| {
            let runs = {
                let mut statement = tx.prepare(
                    "SELECT r.id FROM runs r
                     WHERE r.state='running' AND r.cancel_requested=0
                       AND NOT EXISTS(SELECT 1 FROM run_pauses p WHERE p.run_id=r.id)
                       AND coalesce(
                             (SELECT max(e.at) FROM events e WHERE e.subject=r.id AND e.kind NOT IN ('run.lease_renewal_failed','run.lease_expired')),
                             r.started_at, r.created_at
                           ) < ?1",
                )?;
                statement
                    .query_map([cutoff], |row| row.get::<_, String>(0))?
                    .collect::<Result<Vec<_>, _>>()?
            };
            for run in &runs {
                tx.execute(
                    "INSERT OR IGNORE INTO run_pauses(run_id,reason) VALUES(?1,'stalled')",
                    [run],
                )?;
                crate::repositories::events::append_tx(
                    tx,
                    "run.stalled",
                    run,
                    &json!({"reason":"no_progress","timeout_ms":timeout_ms}),
                    now,
                )?;
            }
            Ok(runs.len())
        })
    }
}
