//! SQL operations for Run queue state and read models.

use crate::PResult;
use rusqlite::{OptionalExtension as _, Transaction, params};
use serde_json::Value;

pub fn run_state_instance_tx(
    tx: &Transaction<'_>,
    run: &str,
) -> PResult<Option<(String, String)>> {
    Ok(tx
        .query_row("SELECT state,instance_id FROM runs WHERE id=?", [run], |row| {
            Ok((row.get(0)?, row.get(1)?))
        })
        .optional()?)
}

pub fn cancel_requested_tx(tx: &Transaction<'_>, run: &str) -> PResult<bool> {
    Ok(tx.query_row(
        "SELECT cancel_requested FROM runs WHERE id=?",
        [run],
        |row| row.get(0),
    )?)
}

pub fn run_json_tx(tx: &Transaction<'_>, run: &str) -> PResult<Option<String>> {
    Ok(tx
        .query_row(
            "SELECT json_object('id',id,'instance_id',instance_id,'state',state,'input',input,
                'report',json(report),'created_at',created_at,'started_at',started_at,
                'finished_at',finished_at) FROM runs WHERE id=?",
            [run],
            |row| row.get(0),
        )
        .optional()?)
}

pub fn remote_dispatch_generation_tx(tx: &Transaction<'_>, run: &str) -> PResult<Option<i64>> {
    Ok(tx
        .query_row(
            "SELECT generation FROM remote_run_dispatches WHERE run_id=?",
            [run],
            |row| row.get(0),
        )
        .optional()?)
}

pub fn clear_run_waits_tx(tx: &Transaction<'_>, run: &str) -> PResult<()> {
    tx.execute("DELETE FROM run_waits WHERE run_id=?", [run])?;
    tx.execute("DELETE FROM run_pauses WHERE run_id=?", [run])?;
    Ok(())
}

pub fn set_run_cancelled_tx(tx: &Transaction<'_>, run: &str) -> PResult<()> {
    tx.execute("UPDATE runs SET cancel_requested=1 WHERE id=?", [run])?;
    Ok(())
}

pub fn set_run_finished_tx(
    tx: &Transaction<'_>,
    run: &str,
    state: &str,
    report: &Value,
    at: i64,
) -> PResult<()> {
    tx.execute(
        "UPDATE runs SET state=?,report=?,finished_at=? WHERE id=?",
        params![state, report.to_string(), at, run],
    )?;
    Ok(())
}
