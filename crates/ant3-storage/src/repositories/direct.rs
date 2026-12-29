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

#[derive(Default)]
pub struct RunFiles<'a> {
    pub records: Vec<crate::registry::board::AttachmentRecord<'a>>,
    pub metadata: Vec<Value>,
}

pub struct DirectInput<'a> {
    pub text: &'a str,
    pub files: &'a RunFiles<'a>,
}

pub fn queue_direct_tx(
    tx: &Transaction<'_>,
    instance: &str,
    request: DirectInput<'_>,
    key: &str,
    run: &str,
    at: i64,
    conversation: Option<(&str, usize)>,
) -> PResult<Value> {
    let input = request.text;
    let mut fingerprint = serde_json::json!({"instance_id": instance, "input": input});
    if let Some((root, _)) = conversation {
        fingerprint["root_id"] = serde_json::json!(root);
    }
    if !request.files.records.is_empty() {
        fingerprint["attachments"] = serde_json::json!(request.files.metadata);
    }
    let fingerprint = fingerprint.to_string();
    if let Some((old, response)) = command_tx(tx, key)? {
        if old != fingerprint {
            return Err(fault(409, "idempotency_conflict"));
        }
        return Ok(serde_json::from_str(&response)?);
    }
    let profile =
        instance_profile_tx(tx, instance)?.ok_or_else(|| fault(404, "instance_not_found"))?;
    let available = if let Some((root, max_instances)) = conversation {
        let authorized: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM instances i
             JOIN presets p ON p.name=i.preset_name AND p.version=i.preset_version
             JOIN board_members m ON m.instance_id=i.id
             WHERE i.id=?1 AND m.root_id=?2 AND p.retired=0)",
            params![instance, root],
            |row| row.get(0),
        )?;
        if !authorized || (profile.0 == "terminated"
            && crate::repositories::fleets::live_instances(tx)? >= max_instances)
        {
            return Err(fault(409, "direct_instance_unavailable"));
        }
        !instance_busy_tx(tx, instance)? && tx.execute(
            "UPDATE instances SET state='busy' WHERE id=?1
             AND (state='terminated' OR
                  (state IN ('ready','suspended') AND (expires_at IS NULL OR expires_at>?2)))",
            params![instance, at],
        )? == 1
    } else {
        profile.0 == "ready" && !instance_busy_tx(tx, instance)?
            && mark_instance_busy_tx(tx, instance)?
    };
    if !available {
        return Err(fault(409, "direct_instance_unavailable"));
    }
    insert_run_tx(tx, run, instance, input, at)?;
    for (position, file) in request.files.records.iter().enumerate() {
        tx.execute(
            "INSERT INTO run_attachments(run_id,position,name,media_type,content) VALUES (?,?,?,?,?)",
            params![run, position, file.name, file.media_type, file.content],
        )?;
    }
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
    if let Some((root, _)) = conversation {
        crate::repositories::events::append_ledger_tx(
            tx,
            "task.input_received",
            root,
            Some(run),
            &serde_json::json!({
                "text": input,
                "instance_id": instance,
                "run_id": run,
                "mode": "direct",
                "restore_terminated": profile.0 == "terminated",
            }),
            at,
        )?;
    }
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

/// Enqueue a Workshop conversation turn on the long-lived Workshop instance.
/// Unlike ordinary direct runs, Workshop turns may queue behind an active turn
/// on the same instance so the user can queue follow-up messages while a reply
/// is still running. The scheduler enforces per-instance serialization in
/// `claim_candidate_tx`.
pub fn queue_workshop_direct_tx(
    tx: &Transaction<'_>,
    instance: &str,
    request: DirectInput<'_>,
    key: &str,
    run: &str,
    at: i64,
) -> PResult<Value> {
    let input = request.text;
    let mut fingerprint = serde_json::json!({"instance_id": instance, "input": input});
    if !request.files.records.is_empty() {
        fingerprint["attachments"] = serde_json::json!(request.files.metadata);
    }
    let fingerprint = fingerprint.to_string();
    if let Some((old, response)) = command_tx(tx, key)? {
        if old != fingerprint {
            return Err(fault(409, "idempotency_conflict"));
        }
        return Ok(serde_json::from_str(&response)?);
    }
    let profile =
        instance_profile_tx(tx, instance)?.ok_or_else(|| fault(404, "instance_not_found"))?;
    let available = match profile.0.as_str() {
        "ready" => mark_instance_busy_tx(tx, instance)?,
        "busy" => true,
        _ => false,
    };
    if !available {
        return Err(fault(409, "direct_instance_unavailable"));
    }
    insert_run_tx(tx, run, instance, input, at)?;
    for (position, file) in request.files.records.iter().enumerate() {
        tx.execute(
            "INSERT INTO run_attachments(run_id,position,name,media_type,content) VALUES (?,?,?,?,?)",
            params![run, position, file.name, file.media_type, file.content],
        )?;
    }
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
