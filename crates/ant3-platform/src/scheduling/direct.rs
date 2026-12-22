//! Direct execution requests that deliberately bypass the task board.
use ant3_storage::error::{PResult, fault};
use ant3_storage::now;
use crate::identity::new_id;
use crate::{
    store::{Store, event},
};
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
            if let Some((old, response)) =
                ant3_storage::repositories::direct::command_tx(tx, key)?
            {
                if old != fingerprint {
                    return Err(fault(409, "idempotency_conflict"));
                }
                return Ok(serde_json::from_str(&response)?);
            }
            let profile = ant3_storage::repositories::direct::instance_profile_tx(tx, instance)?
                .ok_or_else(|| fault(404, "instance_not_found"))?;
            if profile.0 != "ready" {
                return Err(fault(409, "direct_instance_unavailable"));
            }
            if ant3_storage::repositories::direct::instance_busy_tx(tx, instance)? {
                return Err(fault(409, "direct_instance_busy"));
            }
            let run = new_id();
            if !ant3_storage::repositories::direct::mark_instance_busy_tx(tx, instance)? {
                return Err(fault(409, "direct_instance_unavailable"));
            }
            ant3_storage::repositories::direct::insert_run_tx(tx, &run, instance, input, now())?;
            let response = json!({
                "id": run,
                "run_id": run,
                "instance_id": instance,
                "state": "queued",
                "mode": "direct",
                "preset_name": profile.1,
                "preset_version": profile.2,
            });
            ant3_storage::repositories::direct::save_command_tx(
                tx, key, &fingerprint, &response, &run,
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
