//! SQL operations for run lease ownership and dispatch state.

use crate::PResult;
use rusqlite::{OptionalExtension as _, Transaction, params};

pub fn dispatch_stopping_tx(tx: &Transaction<'_>, run: &str) -> PResult<bool> {
    Ok(tx.query_row(
        "SELECT cancel_requested OR EXISTS(SELECT 1 FROM run_pauses WHERE run_id=runs.id)
         FROM runs WHERE id=?",
        [run],
        |row| row.get(0),
    )?)
}

pub fn lease_owner_tx(
    tx: &Transaction<'_>,
    run: &str,
    worker: &str,
    generation: i64,
    token: &str,
    at: i64,
) -> PResult<Option<(String, bool)>> {
    Ok(tx
        .query_row(
            "SELECT r.instance_id,l.dispatched FROM run_leases l JOIN runs r ON r.id=l.run_id
             WHERE r.id=? AND r.state='running' AND l.worker_id=? AND l.generation=?
               AND l.token=? AND l.expires_at>?",
            params![run, worker, generation, token, at],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?)
}

pub fn mark_dispatched_tx(tx: &Transaction<'_>, run: &str) -> PResult<()> {
    tx.execute("UPDATE run_leases SET dispatched=1 WHERE run_id=?", [run])?;
    Ok(())
}

pub fn release_tx(tx: &Transaction<'_>, run: &str) -> PResult<()> {
    tx.execute("UPDATE run_leases SET expires_at=NULL WHERE run_id=?", [run])?;
    Ok(())
}

pub fn requeue_tx(tx: &Transaction<'_>, run: &str) -> PResult<()> {
    tx.execute("UPDATE runs SET state='queued' WHERE id=?", [run])?;
    Ok(())
}
