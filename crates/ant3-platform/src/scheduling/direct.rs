//! Direct execution requests that deliberately bypass the task board.
use crate::{
    domain::*,
    store::{Store, event},
};
use rusqlite::{OptionalExtension, params};
use serde_json::{Value, json};

/// Queue one execution on an already provisioned local instance.
///
/// The instance profile is the selected device and Harness configuration for
/// this first migration slice. The profile remains immutable while the run is
/// active, and the existing run lease loop handles dispatch and recovery.
impl Store {
    pub fn queue_direct_run(&self, instance: &str, input: &str, key: &str) -> PResult<Value> {
        crate::board::key_valid(key)?;
        let input = input.trim();
        if input.is_empty() || input.len() > crate::limits::RUN_INPUT_BYTES {
            return Err(fault(400, "invalid_direct_input"));
        }
        self.board_transaction(|tx| {
            let fingerprint = json!({"instance_id":instance,"input":input}).to_string();
            if let Some((old, response)) = tx
                .query_row(
                    "SELECT fingerprint,response FROM commands WHERE scope='direct' AND key=?",
                    [key],
                    |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
                )
                .optional()?
            {
                if old != fingerprint {
                    return Err(fault(409, "idempotency_conflict"));
                }
                return Ok(serde_json::from_str(&response)?);
            }
            let profile: (String, String, String) = tx
                .query_row(
                    "SELECT state,preset_name,preset_version FROM instances WHERE id=?",
                    [instance],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                )
                .optional()?
                .ok_or_else(|| fault(404, "instance_not_found"))?;
            if profile.0 != "ready" {
                return Err(fault(409, "direct_instance_unavailable"));
            }
            if tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM runs WHERE instance_id=? AND state IN ('queued','running','waiting'))",
                [instance],
                |row| row.get::<_, bool>(0),
            )? {
                return Err(fault(409, "direct_instance_busy"));
            }
            let run = new_id();
            if tx.execute(
                "UPDATE instances SET state='busy' WHERE id=? AND state='ready'",
                [instance],
            )? != 1 {
                return Err(fault(409, "direct_instance_unavailable"));
            }
            tx.execute(
                "INSERT INTO runs(id,instance_id,state,input,created_at) VALUES(?,?,'queued',?,?)",
                params![run, instance, input, now()],
            )?;
            let response = json!({
                "id": run,
                "run_id": run,
                "instance_id": instance,
                "state": "queued",
                "mode": "direct",
                "preset_name": profile.1,
                "preset_version": profile.2,
            });
            tx.execute(
                "INSERT INTO commands(scope,key,fingerprint,response,run_id) VALUES('direct',?,?,?,?)",
                params![key, fingerprint, response.to_string(), run],
            )?;
            event(tx, "run.queued", &run, json!({
                "instance_id": instance,
                "mode": "direct",
                "preset_name": profile.1,
                "preset_version": profile.2,
            }))?;
            Ok(response)
        })
    }
}
