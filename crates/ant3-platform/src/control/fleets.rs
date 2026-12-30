//! Durable fleet intent, bounded reconciliation and operation receipts.
use crate::store::Store;
use ant3_storage::error::{PResult, fault};
use ant3_storage::now;
use ant3_storage::repositories::fleets as fleet_storage;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FleetPlan {
    pub preset_name: String,
    pub preset_version: String,
    pub count: usize,
    #[serde(default = "finite")]
    pub mode: String,
    #[serde(default)]
    pub ttl_seconds: Option<u64>,
    #[serde(default, skip_serializing_if = "serde_json::Map::is_empty")]
    pub parameters: serde_json::Map<String, Value>,
}
fn finite() -> String {
    "finite".into()
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FleetAction {
    pub action: String,
    pub expected_revision: i64,
    #[serde(default)]
    pub count: Option<usize>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Spawn {
    pub preset_name: String,
    pub preset_version: String,
    pub count: usize,
}

fn key_valid(key: &str) -> PResult<()> {
    if key.is_empty() || key.len() > ant3_plugin_api::identity::COMMAND_KEY_BYTES {
        return Err(fault(400, "invalid_idempotency_key"));
    }
    Ok(())
}
impl Store {
    pub fn capacity(&self) -> PResult<Value> {
        let (used, live) = self.database().fleet_capacity()?;
        Ok(
            json!({"limit":crate::limits::INSTANCES,"reserved":used,"active":live,"available":crate::limits::INSTANCES.saturating_sub(used)}),
        )
    }
    pub fn create_fleet(&self, plan: &FleetPlan, key: &str) -> PResult<Value> {
        self.create_fleet_with_wandering(plan, key, None)
    }
    pub(crate) fn create_wandering_fleet(
        &self,
        plan: &FleetPlan,
        key: &str,
        target: usize,
    ) -> PResult<Value> {
        self.create_fleet_with_wandering(plan, key, Some(target))
    }
    fn create_fleet_with_wandering(
        &self,
        plan: &FleetPlan,
        key: &str,
        wandering_target: Option<usize>,
    ) -> PResult<Value> {
        validate_plan(plan, key)?;
        let fingerprint = serde_json::to_string(plan)?;
        let template = self
            .database()
            .fleet_template(&plan.preset_name, &plan.preset_version)?
            .ok_or_else(|| fault(404, "preset_not_found"))?;
        let snapshot = crate::presets::instantiate_configured_storage(
            self,
            serde_json::from_str(&template)?,
            &plan.parameters,
        )?
        .to_string();
        self.database()
            .create_fleet(fleet_storage::FleetCreateCommand {
                preset_name: &plan.preset_name,
                preset_version: &plan.preset_version,
                count: plan.count,
                mode: &plan.mode,
                ttl_seconds: plan.ttl_seconds,
                snapshot: &snapshot,
                key,
                fingerprint: &fingerprint,
                max_instances: crate::limits::INSTANCES,
                wandering: wandering_target.is_some(),
                wandering_target,
                at: now(),
            })
    }
    pub fn fleet_action(&self, fleet: &str, action: &FleetAction, key: &str) -> PResult<Value> {
        key_valid(key)?;
        if !["scale", "terminate"].contains(&action.action.as_str())
            || action.expected_revision < 1
            || (action.action == "scale"
                && action.count.is_none_or(|n| n > crate::limits::INSTANCES))
            || (action.action == "terminate" && action.count.is_some())
        {
            return Err(fault(400, "invalid_fleet_action"));
        }
        let fingerprint = serde_json::to_string(action)?;
        self.database()
            .apply_fleet_action(fleet_storage::FleetActionCommand {
                fleet,
                action: &action.action,
                expected_revision: action.expected_revision,
                count: action.count,
                key,
                fingerprint: &fingerprint,
                max_instances: crate::limits::INSTANCES,
                at: now(),
            })
    }
    pub fn fleet(&self, fleet: &str) -> PResult<Value> {
        self.database().fleet(fleet)
    }
    pub fn fleets(&self) -> PResult<Vec<Value>> {
        self.database().fleets()
    }
    pub fn operation(&self, id: &str) -> PResult<Value> {
        self.database().operation(id)
    }
    pub fn reconcile_fleets(&self) -> PResult<()> {
        self.database().reconcile_fleets_with(
            8,
            now(),
            should_replenish_fleet,
            decide_fleet_reconcile,
        )
    }
}

fn validate_plan(plan: &FleetPlan, key: &str) -> PResult<()> {
    key_valid(key)?;
    if plan.count == 0
        || plan.count > crate::limits::INSTANCES
        || !["finite", "maintain"].contains(&plan.mode.as_str())
        || plan
            .ttl_seconds
            .is_some_and(|ttl| ttl == 0 || ttl > crate::limits::FLEET_MAX_TTL_SECONDS)
    {
        return Err(fault(400, "invalid_fleet_plan"));
    }
    Ok(())
}

impl Store {
    pub fn spawn(&self, input: &Spawn, key: &str) -> PResult<Value> {
        self.spawn_with_ttl(input, key, None)
    }
    pub fn spawn_with_ttl(
        &self,
        input: &Spawn,
        key: &str,
        ttl_seconds: Option<u64>,
    ) -> PResult<Value> {
        if ttl_seconds.is_some_and(|ttl| ttl == 0 || ttl > 30 * 24 * 60 * 60) {
            return Err(fault(400, "invalid_ttl"));
        }
        if input.count == 0
            || input.count > crate::limits::INSTANCES
            || key.is_empty()
            || key.len() > ant3_plugin_api::identity::COMMAND_KEY_BYTES
        {
            return Err(fault(400, "invalid_spawn_or_idempotency_key"));
        }
        let fingerprint = match ttl_seconds {
            Some(ttl) => json!({"spawn":input,"ttl_seconds":ttl}).to_string(),
            None => serde_json::to_string(input)?,
        };
        let template = self
            .database()
            .fleet_template(&input.preset_name, &input.preset_version)?
            .ok_or_else(|| fault(404, "preset_not_found"))?;
        let snapshot = crate::presets::instantiate_configured_storage(
            self,
            serde_json::from_str(&template)?,
            &serde_json::Map::new(),
        )?
        .to_string();
        self.database()
            .spawn_fleet(fleet_storage::SpawnFleetCommand {
                preset_name: &input.preset_name,
                preset_version: &input.preset_version,
                count: input.count,
                ttl_seconds,
                snapshot: &snapshot,
                key,
                fingerprint: &fingerprint,
                max_instances: crate::limits::INSTANCES,
                at: now(),
            })
    }
}

pub(crate) fn should_replenish_fleet(state: &str) -> bool {
    state != "draining"
}

pub(crate) fn decide_fleet_reconcile(
    snapshot: fleet_storage::FleetReconcileSnapshot<'_>,
) -> fleet_storage::FleetReconcileDecision {
    let settled = snapshot.retiring == 0
        && snapshot.unmet == 0
        && (snapshot.mode != "maintain" || snapshot.live == snapshot.desired);
    let next_state = if snapshot.state == "draining" {
        if snapshot.live == 0 {
            "terminated"
        } else {
            "draining"
        }
    } else if settled {
        if snapshot.mode == "finite" && snapshot.live == 0 {
            "completed"
        } else {
            "active"
        }
    } else {
        "provisioning"
    };
    let complete_operations = (snapshot.state == "draining" && snapshot.live == 0)
        || (snapshot.state != "draining" && settled);
    fleet_storage::FleetReconcileDecision {
        next_state,
        complete_operations,
    }
}
