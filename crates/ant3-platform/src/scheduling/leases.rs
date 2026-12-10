//! Expiring execution ownership for the Run queue.
use super::runs::{claim_run, finish_run};
use crate::{
    domain::*,
    store::{Store, event},
};
use rusqlite::{OptionalExtension, Transaction, params};
use serde_json::{Value, json};
use std::time::Duration;

#[derive(Clone)]
pub struct RunLease {
    pub run_id: String,
    worker_id: String,
    generation: i64,
    token: String,
}

pub struct ClaimedRun {
    pub lease: RunLease,
    pub payload: Value,
}

impl Store {
    pub fn claim_run_lease(
        &self,
        worker_id: &str,
        duration: Duration,
    ) -> PResult<Option<ClaimedRun>> {
        if !valid_name(worker_id) {
            return Err(fault(400, "invalid_run_worker"));
        }
        self.board_transaction(|tx| {
            let at = now();
            let expires_at = deadline(at, duration)?;
            recover_leases(tx, at, false)?;
            let Some((run_id, payload)) = claim_run(tx, at)? else {
                return Ok(None);
            };
            let token = uuid::Uuid::new_v4().simple().to_string();
            let generation = tx.query_row(
                "INSERT INTO run_leases(run_id,worker_id,generation,token,expires_at)
                 VALUES(?,?,1,?,?)
                 ON CONFLICT(run_id) DO UPDATE SET worker_id=excluded.worker_id,
                   generation=run_leases.generation+1, token=excluded.token,
                   expires_at=excluded.expires_at, dispatched=0
                 RETURNING generation",
                params![run_id, worker_id, token, expires_at],
                |row| row.get(0),
            )?;
            event(
                tx,
                "run.claimed",
                &run_id,
                json!({"worker_id":worker_id,"generation":generation}),
            )?;
            let lease = RunLease {
                run_id,
                worker_id: worker_id.into(),
                generation,
                token,
            };
            Ok(Some(ClaimedRun { lease, payload }))
        })
    }

    pub fn begin_run_dispatch(&self, lease: &RunLease) -> PResult<()> {
        self.board_transaction(|tx| {
            let (_, dispatched) = lease_owner(tx, lease, now())?;
            if dispatched {
                return Err(fault(409, "run_already_dispatched"));
            }
            let stopping: bool = tx.query_row(
                "SELECT cancel_requested OR EXISTS(SELECT 1 FROM run_pauses WHERE run_id=runs.id)
                 FROM runs WHERE id=?",
                [&lease.run_id],
                |row| row.get(0),
            )?;
            if stopping {
                return Err(fault(409, "run_dispatch_cancelled"));
            }
            tx.execute(
                "UPDATE run_leases SET dispatched=1 WHERE run_id=?",
                [&lease.run_id],
            )?;
            Ok(())
        })
    }

    pub fn renew_run_lease(&self, lease: &RunLease, duration: Duration) -> PResult<()> {
        self.board_transaction(|tx| {
            let at = now();
            lease_owner(tx, lease, at)?;
            tx.execute(
                "UPDATE run_leases SET expires_at=? WHERE run_id=?",
                params![deadline(at, duration)?, lease.run_id],
            )?;
            Ok(())
        })
    }

    pub fn finish_run_lease(&self, lease: &RunLease, state: &str, report: Value) -> PResult<()> {
        if !matches!(state, "completed" | "cancelled" | "failed" | "interrupted") {
            return Err(fault(400, "invalid_run_outcome"));
        }
        self.board_transaction(|tx| {
            let (agent, dispatched) = lease_owner(tx, lease, now())?;
            if !dispatched && state != "cancelled" {
                return Err(fault(409, "run_dispatch_required"));
            }
            finish_run(tx, &lease.run_id, &agent, state, report)?;
            release(tx, &lease.run_id)?;
            crate::lifecycle::reconcile(tx)
        })
    }

    pub fn recover_expired_run_leases(&self) -> PResult<()> {
        self.board_transaction(|tx| recover_leases(tx, now(), false))
    }
}

fn deadline(at: i64, duration: Duration) -> PResult<i64> {
    let milliseconds = i64::try_from(duration.as_millis())
        .ok()
        .filter(|value| (1..=300_000).contains(value))
        .ok_or_else(|| fault(400, "invalid_run_lease_duration"))?;
    Ok(at + milliseconds)
}

fn lease_owner(tx: &Transaction<'_>, lease: &RunLease, at: i64) -> PResult<(String, bool)> {
    tx.query_row(
        "SELECT r.instance_id,l.dispatched FROM run_leases l JOIN runs r ON r.id=l.run_id
         WHERE r.id=? AND r.state='running' AND l.worker_id=? AND l.generation=? AND l.token=?
           AND l.expires_at>?",
        params![
            lease.run_id,
            lease.worker_id,
            lease.generation,
            lease.token,
            at
        ],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )
    .optional()?
    .ok_or_else(|| fault(409, "run_lease_lost"))
}

pub(crate) fn require_dispatched_lease(tx: &Transaction<'_>, lease: &RunLease) -> PResult<()> {
    let (_, dispatched) = lease_owner(tx, lease, now())?;
    if !dispatched {
        return Err(fault(409, "run_dispatch_required"));
    }
    Ok(())
}

fn release(tx: &Transaction<'_>, run_id: &str) -> PResult<()> {
    tx.execute(
        "UPDATE run_leases SET expires_at=NULL WHERE run_id=?",
        [run_id],
    )?;
    Ok(())
}

/// On local daemon restart, undispatched claims can be released immediately.
/// The existing session recovery still resolves dispatched Runs and their receipts.
pub(super) fn recover_unstarted_leases(tx: &Transaction<'_>) -> PResult<()> {
    recover_leases(tx, i64::MAX, true)
}

fn recover_leases(tx: &Transaction<'_>, at: i64, unstarted_only: bool) -> PResult<()> {
    let rows = {
        let mut statement = tx.prepare(
            "SELECT r.id,r.instance_id,r.cancel_requested,l.dispatched
             FROM run_leases l JOIN runs r ON r.id=l.run_id
             WHERE l.expires_at<=? AND r.state='running' AND (NOT ? OR l.dispatched=0)
             ORDER BY l.expires_at,l.run_id",
        )?;
        statement
            .query_map(params![at, unstarted_only], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, bool>(2)?,
                    row.get::<_, bool>(3)?,
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?
    };
    for (run, agent, cancelled, dispatched) in rows {
        if dispatched {
            finish_run(
                tx,
                &run,
                &agent,
                "interrupted",
                json!({"error":{"code":"interrupted_outcome_unknown"}}),
            )?;
        } else if cancelled {
            finish_run(
                tx,
                &run,
                &agent,
                "cancelled",
                json!({"error":{"code":"cancelled"}}),
            )?;
        } else {
            tx.execute("UPDATE runs SET state='queued' WHERE id=?", [&run])?;
        }
        release(tx, &run)?;
        event(
            tx,
            "run.lease_released",
            &run,
            json!({"dispatched":dispatched}),
        )?;
    }
    Ok(())
}
