//! SQL operations for direct execution queueing.

use crate::{PResult, error::fault};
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

pub fn queue_direct_tx(
    tx: &Transaction<'_>,
    instance: &str,
    input: &str,
    key: &str,
    run: &str,
    at: i64,
) -> PResult<Value> {
    let fingerprint = serde_json::json!({"instance_id": instance, "input": input}).to_string();
    if let Some((old, response)) = command_tx(tx, key)? {
        if old != fingerprint {
            return Err(fault(409, "idempotency_conflict"));
        }
        return Ok(serde_json::from_str(&response)?);
    }
    let profile = instance_profile_tx(tx, instance)?
        .ok_or_else(|| fault(404, "instance_not_found"))?;
    if profile.0 != "ready" {
        return Err(fault(409, "direct_instance_unavailable"));
    }
    if instance_busy_tx(tx, instance)? || !mark_instance_busy_tx(tx, instance)? {
        return Err(fault(409, "direct_instance_unavailable"));
    }
    insert_run_tx(tx, run, instance, input, at)?;
    let response = serde_json::json!({
        "id": run,
        "run_id": run,
        "instance_id": instance,
        "state": "queued",
        "mode": "direct",
        "preset_name": profile.1,
        "preset_version": profile.2,
    });
    save_command_tx(tx, key, &fingerprint, &response, run)?;
    crate::repositories::events::append_tx(
        tx,
        "run.queued",
        run,
        &serde_json::json!({
            "instance_id": instance,
            "mode": "direct",
            "preset_name": profile.1,
            "preset_version": profile.2,
        }),
        at,
    )?;
    Ok(response)
}

pub fn active_run_tx(tx: &Transaction<'_>, run: &str) -> PResult<bool> {
    Ok(tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM commands c JOIN runs r ON r.id=c.run_id
        WHERE c.scope='direct' AND c.run_id=? AND r.state='running' AND r.cancel_requested=0)",
        [run],
        |row| row.get(0),
    )?)
}

impl crate::Database {
    pub fn direct_run_active(&self, run: &str) -> PResult<bool> {
        self.transaction(|tx| active_run_tx(tx, run))
    }
}
