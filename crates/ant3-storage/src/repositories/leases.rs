//! SQL operations for run lease ownership and dispatch state.

use crate::PResult;
use rusqlite::{OptionalExtension as _, Transaction, params};

pub type ExpiredLeaseRow = (String, String, bool, bool, bool, bool);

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

pub fn worker_busy_tx(tx: &Transaction<'_>, worker: &str, capacity: usize, at: i64) -> PResult<bool> {
    Ok(tx.query_row(
        "SELECT count(*)>=? FROM run_leases l JOIN runs r ON r.id=l.run_id
         WHERE l.worker_id=? AND l.expires_at>? AND r.state='running'",
        params![capacity, worker, at],
        |row| row.get(0),
    )?)
}

pub fn clear_polls_before_tx(tx: &Transaction<'_>, at: i64) -> PResult<()> {
    tx.execute("DELETE FROM remote_worker_polls WHERE available_until<=?", [at])?;
    Ok(())
}

pub fn clear_worker_polls_tx(tx: &Transaction<'_>, worker: &str, workspace: &str) -> PResult<()> {
    tx.execute(
        "DELETE FROM remote_worker_polls WHERE worker_id IN (?,?)",
        params![worker, workspace],
    )?;
    Ok(())
}

pub fn save_poll_tx(tx: &Transaction<'_>, worker: &str, until: i64) -> PResult<()> {
    tx.execute(
        "INSERT INTO remote_worker_polls(worker_id,available_until) VALUES(?,?)
         ON CONFLICT(worker_id) DO UPDATE SET available_until=excluded.available_until",
        params![worker, until],
    )?;
    Ok(())
}

pub fn clear_poll_tx(tx: &Transaction<'_>, worker: &str) -> PResult<()> {
    tx.execute("DELETE FROM remote_worker_polls WHERE worker_id=?", [worker])?;
    Ok(())
}

pub fn board_member_for_run_tx(tx: &Transaction<'_>, run: &str) -> PResult<(String, String)> {
    Ok(tx.query_row(
        "SELECT root_id,task_id FROM board_members WHERE run_id=?",
        [run],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?)
}

pub fn agent_id_for_instance_tx(tx: &Transaction<'_>, instance: &str) -> PResult<Option<String>> {
    Ok(tx
        .query_row(
            "SELECT agent_id FROM swarm_incarnations WHERE instance_id=?",
            [instance],
            |row| row.get(0),
        )
        .optional()?)
}

pub fn create_or_refresh_lease_tx(
    tx: &Transaction<'_>,
    run: &str,
    worker: &str,
    token: &str,
    expires: i64,
) -> PResult<i64> {
    Ok(tx.query_row(
        "INSERT INTO run_leases(run_id,worker_id,generation,token,expires_at)
         VALUES(?,?,1,?,?) ON CONFLICT(run_id) DO UPDATE SET worker_id=excluded.worker_id,
            generation=run_leases.generation+1,token=excluded.token,
            expires_at=excluded.expires_at,dispatched=0 RETURNING generation",
        params![run, worker, token, expires],
        |row| row.get(0),
    )?)
}

pub fn portable_task_tx(tx: &Transaction<'_>, run: &str) -> PResult<Option<String>> {
    Ok(tx
        .query_row(
            "SELECT m.task_id FROM board_members m JOIN board_portable_tasks p
             ON p.task_id=m.task_id WHERE m.run_id=?",
            [run],
            |row| row.get(0),
        )
        .optional()?)
}

pub fn record_remote_dispatch_tx(tx: &Transaction<'_>, run: &str, generation: i64) -> PResult<()> {
    tx.execute(
        "INSERT INTO remote_run_dispatches(run_id,generation) VALUES(?,?)
         ON CONFLICT(run_id) DO UPDATE SET generation=excluded.generation",
        params![run, generation],
    )?;
    Ok(())
}

pub fn renew_tx(tx: &Transaction<'_>, run: &str, expires: i64) -> PResult<()> {
    tx.execute("UPDATE run_leases SET expires_at=? WHERE run_id=?", params![expires, run])?;
    Ok(())
}

pub fn remote_settle_fingerprint_tx(
    tx: &Transaction<'_>,
    key: &str,
    worker: &str,
    generation: i64,
    token: &str,
) -> PResult<Option<String>> {
    Ok(tx
        .query_row(
            "SELECT c.fingerprint FROM commands c JOIN run_leases l ON l.run_id=c.run_id
             WHERE c.scope='remote.settle' AND c.key=? AND l.worker_id=?
               AND l.generation=? AND l.token=?",
            params![key, worker, generation, token],
            |row| row.get(0),
        )
        .optional()?)
}

pub fn save_remote_settle_tx(tx: &Transaction<'_>, key: &str, fingerprint: &str, run: &str) -> PResult<()> {
    tx.execute(
        "INSERT INTO commands(scope,key,fingerprint,response,run_id)
         VALUES('remote.settle',?,?,'{}',?)",
        params![key, fingerprint, run],
    )?;
    Ok(())
}

pub fn has_remote_shell_tx(tx: &Transaction<'_>, run: &str) -> PResult<bool> {
    Ok(tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM commands WHERE run_id=? AND scope='remote.shell')",
        [run],
        |row| row.get(0),
    )?)
}

impl crate::Database {
    pub fn begin_run_dispatch(
        &self,
        lease: &ant3_plugin_api::lease::RunLease,
        at: i64,
    ) -> PResult<()> {
        self.immediate_transaction(|tx| {
            let owner = lease_owner_tx(
                tx,
                &lease.run_id,
                &lease.worker_id,
                lease.generation,
                &lease.token,
                at,
            )?
            .ok_or_else(|| crate::fault(409, "run_lease_lost"))?;
            if owner.1 {
                return Err(crate::fault(409, "run_already_dispatched"));
            }
            if dispatch_stopping_tx(tx, &lease.run_id)? {
                return Err(crate::fault(409, "run_dispatch_cancelled"));
            }
            mark_dispatched_tx(tx, &lease.run_id)
        })
    }

    pub fn renew_run_lease(
        &self,
        lease: &ant3_plugin_api::lease::RunLease,
        expires_at: i64,
        at: i64,
    ) -> PResult<()> {
        self.immediate_transaction(|tx| {
            lease_owner_tx(
                tx,
                &lease.run_id,
                &lease.worker_id,
                lease.generation,
                &lease.token,
                at,
            )?
            .ok_or_else(|| crate::fault(409, "run_lease_lost"))?;
            renew_tx(tx, &lease.run_id, expires_at)
        })
    }
}

pub fn reserve_remote_shell_tx(
    tx: &Transaction<'_>,
    key: &str,
    digest: &str,
    run: &str,
) -> PResult<bool> {
    Ok(tx.execute(
        "INSERT INTO commands(scope,key,fingerprint,response,run_id)
         VALUES('remote.shell',?,?,'{}',?) ON CONFLICT(scope,key) DO NOTHING",
        params![key, digest, run],
    )? == 1)
}

pub fn expired_lease_rows_tx(
    tx: &Transaction<'_>, at: i64, unstarted_only: bool,
) -> PResult<Vec<ExpiredLeaseRow>> {
    let mut statement = tx.prepare(
        "SELECT r.id,r.instance_id,r.cancel_requested,l.dispatched,d.run_id IS NOT NULL,
                EXISTS(SELECT 1 FROM run_pauses p WHERE p.run_id=r.id)
         FROM run_leases l JOIN runs r ON r.id=l.run_id
         LEFT JOIN remote_run_dispatches d ON d.run_id=l.run_id AND d.generation=l.generation
         WHERE l.expires_at<=? AND r.state='running'
           AND (NOT ? OR l.dispatched=0 OR d.run_id IS NOT NULL)
         ORDER BY l.expires_at,l.run_id",
    )?;
    Ok(statement.query_map(params![at, unstarted_only], |row| {
        Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?, row.get(5)?))
    })?.collect::<Result<Vec<_>, _>>()?)
}

pub fn portable_snapshot_tx(tx: &Transaction<'_>, run: &str) -> PResult<Option<(String, String)>> {
    Ok(tx.query_row(
        "SELECT m.task_id,i.snapshot FROM board_members m JOIN runs r ON r.id=m.run_id
         JOIN instances i ON i.id=r.instance_id JOIN board_portable_tasks p ON p.task_id=m.task_id
         WHERE m.run_id=? AND m.claimed_task_id=m.task_id",
        [run],
        |row| Ok((row.get(0)?, row.get(1)?)),
    ).optional()?)
}
