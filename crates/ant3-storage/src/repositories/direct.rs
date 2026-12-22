//! SQL operations for direct execution queueing.

use crate::PResult;
use rusqlite::{OptionalExtension as _, Transaction, params};
use serde_json::Value;

pub fn command_tx(tx: &Transaction<'_>, key: &str) -> PResult<Option<(String, String)>> {
    Ok(tx
        .query_row(
            "SELECT fingerprint,response FROM commands WHERE scope='direct' AND key=?",
            [key],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?)
}

pub fn instance_profile_tx(
    tx: &Transaction<'_>,
    instance: &str,
) -> PResult<Option<(String, String, String)>> {
    Ok(tx
        .query_row(
            "SELECT state,preset_name,preset_version FROM instances WHERE id=?",
            [instance],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()?)
}

pub fn instance_busy_tx(tx: &Transaction<'_>, instance: &str) -> PResult<bool> {
    Ok(tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM runs WHERE instance_id=?
            AND state IN ('queued','running','waiting'))",
        [instance],
        |row| row.get(0),
    )?)
}

pub fn mark_instance_busy_tx(tx: &Transaction<'_>, instance: &str) -> PResult<bool> {
    Ok(tx.execute(
        "UPDATE instances SET state='busy' WHERE id=? AND state='ready'",
        [instance],
    )? == 1)
}

pub fn insert_run_tx(
    tx: &Transaction<'_>,
    run: &str,
    instance: &str,
    input: &str,
    at: i64,
) -> PResult<()> {
    tx.execute(
        "INSERT INTO runs(id,instance_id,state,input,created_at)
         VALUES(?,?,'queued',?,?)",
        params![run, instance, input, at],
    )?;
    Ok(())
}

pub fn save_command_tx(
    tx: &Transaction<'_>,
    key: &str,
    fingerprint: &str,
    response: &Value,
    run: &str,
) -> PResult<()> {
    tx.execute(
        "INSERT INTO commands(scope,key,fingerprint,response,run_id)
         VALUES('direct',?,?,?,?)",
        params![key, fingerprint, response.to_string(), run],
    )?;
    Ok(())
}

pub fn active_run_tx(tx: &Transaction<'_>, run: &str) -> PResult<bool> {
    Ok(tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM commands c JOIN runs r ON r.id=c.run_id
        WHERE c.scope='direct' AND c.run_id=? AND r.state='running' AND r.cancel_requested=0)",
        [run],
        |row| row.get(0),
    )?)
}
