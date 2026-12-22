//! Durable fleet intent, bounded reconciliation and operation receipts.
use crate::identity::new_id;
use crate::store::{Store, event};
use ant3_storage::error::{PResult, fault};
use ant3_storage::now;
use ant3_storage::repositories::fleets as fleet_storage;
use rusqlite::Transaction;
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

fn replay(tx: &Transaction<'_>, command: &str, fingerprint: &str) -> PResult<Option<Value>> {
    let row = ant3_storage::repositories::commands::command_response(tx, "platform", command)?;
    match row {
        Some((old, body)) if old == fingerprint => Ok(Some(serde_json::from_str(&body)?)),
        Some(_) => Err(fault(409, "idempotency_conflict")),
        None => Ok(None),
    }
}
fn key_valid(key: &str) -> PResult<()> {
    if key.is_empty() || key.len() > ant3_plugin_api::identity::COMMAND_KEY_BYTES {
        return Err(fault(400, "invalid_idempotency_key"));
    }
    Ok(())
}
fn receipt(
    tx: &Transaction<'_>,
    fleet: &str,
    kind: &str,
    revision: i64,
    command: &str,
    fingerprint: &str,
) -> PResult<Value> {
    let target = fleet_storage::desired_count(tx, fleet)?;
    let op = new_id();
    let response = json!({"operation_id":op,"fleet_id":fleet,"revision":revision,"desired_count":target,"state":"pending","links":{"operation":format!("/api/v1/operations/{op}"),"fleet":format!("/api/v1/agent-fleets/{fleet}")}});
    fleet_storage::insert_operation_command(
        tx,
        fleet_storage::OperationCommand {
            command,
            fingerprint,
            response: &response.to_string(),
            operation_id: &op,
            fleet,
            kind,
            revision,
            target,
            at: now(),
        },
    )?;
    event(
        tx,
        "operation.accepted",
        &op,
        json!({"fleet_id":fleet,"kind":kind,"revision":revision}),
    )?;
    Ok(response)
}

// Reserve missing desired slots as well as all still-live instances, including retirees.
// A retiring slot keeps its capacity until the old generation is terminal.
pub(crate) fn quota_used(tx: &Transaction<'_>) -> PResult<usize> {
    fleet_storage::quota_used(tx)
}
fn enable_slots(tx: &Transaction<'_>, fleet: &str, count: usize) -> PResult<()> {
    fleet_storage::enable_slots(tx, fleet, count)
}

impl Store {
    pub fn capacity(&self) -> PResult<Value> {
        self.transaction(|tx| {
            let used = quota_used(tx)?;
            let live = fleet_storage::live_instances(tx)?;
            Ok(json!({"limit":crate::limits::INSTANCES,"reserved":used,"active":live,"available":crate::limits::INSTANCES.saturating_sub(used)}))
        })
    }
    pub fn create_fleet(&self, plan: &FleetPlan, key: &str) -> PResult<Value> {
        self.transaction(|tx| create_in(tx, plan, key))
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
        self.transaction(|tx| {
            let command = format!("fleet-action:{fleet}:{key}");
            let fingerprint = serde_json::to_string(action)?;
            if let Some(value) = replay(tx, &command, &fingerprint)? {
                return Ok(value);
            }
            let (state, revision) = fleet_storage::fleet_state(tx, fleet)?
                .ok_or_else(|| fault(404, "fleet_not_found"))?;
            if action.action == "scale" && fleet_storage::preset_retired(tx, fleet)? {
                return Err(fault(410, "preset_retired"));
            }
            if revision != action.expected_revision {
                return Err(fault(409, "fleet_revision_conflict"));
            }
            if ["draining", "terminated"].contains(&state.as_str()) {
                return Err(fault(409, "fleet_terminal"));
            }
            let active = fleet_storage::operation_active(tx, fleet)?;
            if active && action.action != "terminate" {
                return Err(fault(409, "fleet_operation_in_progress"));
            }
            if active {
                fleet_storage::supersede_operations(tx, fleet, now())?;
                event(
                    tx,
                    "fleet.operations_superseded",
                    fleet,
                    json!({"reason":"terminate"}),
                )?;
            }
            let count = if action.action == "terminate" {
                0
            } else {
                action.count.unwrap()
            };
            let next = if action.action == "terminate" {
                "draining"
            } else {
                "provisioning"
            };
            fleet_storage::set_intent(tx, fleet, count, next)?;
            enable_slots(tx, fleet, count)?;
            if action.action == "scale" {
                fleet_storage::clear_unfulfilled_slots(tx, fleet)?;
            }
            retire(tx, fleet)?;
            if quota_used(tx)? > crate::limits::INSTANCES {
                return Err(fault(409, "instance_quota_exceeded"));
            }
            event(
                tx,
                "fleet.intent_changed",
                fleet,
                json!({"desired_count":count,"state":next,"revision":revision+1}),
            )?;
            receipt(
                tx,
                fleet,
                &action.action,
                revision + 1,
                &command,
                &fingerprint,
            )
        })
    }
    pub fn fleet(&self, fleet: &str) -> PResult<Value> {
        self.transaction(|tx| fleet_json(tx, fleet, true))
    }
    pub fn fleets(&self) -> PResult<Vec<Value>> {
        self.transaction(|tx| {
            let ids = fleet_storage::fleet_ids(tx)?;
            ids.iter().map(|id| fleet_json(tx, id, false)).collect()
        })
    }
    pub fn operation(&self, id: &str) -> PResult<Value> {
        self.transaction(|tx| operation_json(tx, id))
    }
    pub fn reconcile_fleets(&self) -> PResult<()> {
        self.board_transaction(reconcile)
    }
}
fn operation_json(tx: &Transaction<'_>, id: &str) -> PResult<Value> {
    fleet_storage::operation_json(tx, id)
}
fn fleet_json(tx: &Transaction<'_>, fleet: &str, details: bool) -> PResult<Value> {
    fleet_storage::fleet_json(tx, fleet, details)
}

fn retire(tx: &Transaction<'_>, fleet: &str) -> PResult<()> {
    let retirees = fleet_storage::retiree_ids(tx, fleet)?;
    for agent in retirees {
        crate::lifecycle::drain(tx, &agent, false)?;
    }
    Ok(())
}

pub(crate) fn reconcile(tx: &Transaction<'_>) -> PResult<()> {
    crate::lifecycle::reconcile(tx)?;
    let rows = fleet_storage::reconcile_fleets(tx)?;
    let mut remaining = 8;
    for (fleet, mode, state, snapshot, name, version, ttl, desired) in rows {
        ant3_storage::repositories::commands::set_operation_running(tx, &fleet, now())?;
        retire(tx, &fleet)?;
        if state != "draining" {
            let missing = fleet_storage::missing_slots(tx, &fleet, &mode, remaining)?;
            for (slot, generation) in missing {
                let agent = new_id();
                let generation = generation + 1;
                let created_at = now();
                let expires_at = ttl.map(|seconds| created_at + seconds * 1000);
                fleet_storage::insert_ready_instance(
                    tx,
                    fleet_storage::ReadyInstance {
                        id: &agent,
                        fleet: &fleet,
                        name: &name,
                        version: &version,
                        snapshot: &snapshot,
                        created_at,
                        expires_at,
                        slot: slot as usize,
                    },
                )?;
                fleet_storage::update_slot(tx, &fleet, slot, generation, &agent)?;
                event(
                    tx,
                    "instance.created",
                    &agent,
                    json!({"fleet_id":fleet,"slot":slot,"generation":generation}),
                )?;
                remaining -= 1;
            }
        }
        let (live, retiring, unmet) = fleet_storage::reconcile_counts(tx, &fleet, &mode)?;
        let settled = retiring == 0 && unmet == 0 && (mode != "maintain" || live == desired);
        let next = if state == "draining" {
            if live == 0 { "terminated" } else { "draining" }
        } else if settled {
            if mode == "finite" && live == 0 {
                "completed"
            } else {
                "active"
            }
        } else {
            "provisioning"
        };
        if state != next {
            fleet_storage::set_fleet_state(tx, &fleet, next)?;
            event(
                tx,
                "fleet.reconciled",
                &fleet,
                json!({"from":state,"to":next,"current_count":live,"desired_count":desired}),
            )?;
        }
        if (state == "draining" && live == 0) || (state != "draining" && settled) {
            let changed =
                ant3_storage::repositories::commands::complete_fleet_operations(tx, &fleet, now())?;
            if changed > 0 {
                event(
                    tx,
                    "fleet.operation_completed",
                    &fleet,
                    json!({"state":next}),
                )?;
            }
        }
    }
    Ok(())
}

pub(crate) fn create_in(tx: &Transaction<'_>, plan: &FleetPlan, key: &str) -> PResult<Value> {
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

    let command = format!("fleet-create:{key}");
    let fingerprint = serde_json::to_string(plan)?;
    if let Some(value) = replay(tx, &command, &fingerprint)? {
        return Ok(value);
    }
    let legacy = ant3_storage::repositories::commands::command_response(
        tx,
        "platform",
        &format!("spawn:{key}"),
    )?;
    if let Some((old, response)) = legacy {
        let input = Spawn {
            preset_name: plan.preset_name.clone(),
            preset_version: plan.preset_version.clone(),
            count: plan.count,
        };
        let fingerprint = match plan.ttl_seconds {
            Some(ttl) => json!({"spawn":input,"ttl_seconds":ttl}).to_string(),
            None => serde_json::to_string(&input)?,
        };
        if plan.mode != "finite" || !plan.parameters.is_empty() || old != fingerprint {
            return Err(fault(409, "idempotency_conflict"));
        }
        return Ok(serde_json::from_str(&response)?);
    }
    crate::lifecycle::reconcile(tx)?;
    if quota_used(tx)? + plan.count > crate::limits::INSTANCES {
        return Err(fault(409, "instance_quota_exceeded"));
    }
    let template = fleet_storage::fleet_template(tx, &plan.preset_name, &plan.preset_version)?
        .ok_or_else(|| fault(404, "preset_not_found"))?;
    let snapshot = crate::presets::instantiate_configured(
        tx,
        serde_json::from_str(&template)?,
        &plan.parameters,
    )?
    .to_string();
    let fleet = new_id();
    fleet_storage::insert_fleet(
        tx,
        fleet_storage::FleetInsert {
            id: &fleet,
            name: &plan.preset_name,
            version: &plan.preset_version,
            snapshot: &snapshot,
            mode: &plan.mode,
            desired: plan.count,
            ttl: plan.ttl_seconds,
            at: now(),
        },
    )?;
    enable_slots(tx, &fleet, plan.count)?;
    event(
        tx,
        "fleet.created",
        &fleet,
        json!({"desired_count":plan.count,"mode":plan.mode}),
    )?;
    receipt(tx, &fleet, "create", 1, &command, &fingerprint)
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
        self.transaction(|tx| {
            let fingerprint = match ttl_seconds {
                Some(ttl) => json!({"spawn":input,"ttl_seconds":ttl}).to_string(),
                None => serde_json::to_string(input)?,
            };
            if let Some((old,response)) = ant3_storage::repositories::commands::command_response(tx, "platform", &format!("spawn:{key}"))? {
                if old != fingerprint { return Err(fault(409,"idempotency_conflict")); }
                return Ok(serde_json::from_str(&response)?);
            }
            crate::lifecycle::reconcile(tx)?;
            let current = crate::fleets::quota_used(tx)?;
            if current + input.count > crate::limits::INSTANCES { return Err(fault(409,"instance_quota_exceeded")); }
            let template = fleet_storage::fleet_template(tx, &input.preset_name, &input.preset_version)?
                .ok_or_else(||fault(404,"preset_not_found"))?;
            let snapshot=crate::presets::instantiate_configured(tx, serde_json::from_str(&template)?, &serde_json::Map::new())?.to_string();
            let fleet = new_id();
            let expires_at = ttl_seconds.map(|ttl| now() + (ttl * 1000) as i64);
            fleet_storage::insert_active_fleet(tx, fleet_storage::FleetInsert {
                id: &fleet, name: &input.preset_name, version: &input.preset_version, snapshot: &snapshot,
                mode: "finite", desired: input.count, ttl: ttl_seconds, at: now(),
            })?;
            let mut ids=vec![];
            for slot in 0..input.count {
                let agent=new_id();
                fleet_storage::insert_ready_instance(tx, fleet_storage::ReadyInstance {
                    id: &agent,
                    fleet: &fleet,
                    name: &input.preset_name,
                    version: &input.preset_version,
                    snapshot: &snapshot,
                    created_at: now(),
                    expires_at,
                    slot,
                })?;
                fleet_storage::insert_fulfilled_slot(tx, &fleet, slot, &agent)?;
                event(tx,"instance.created",&agent,json!({"fleet_id":fleet}))?;
                ids.push(agent);
            }
            let response=json!({"fleet_id":fleet,"instance_ids":ids,"count":input.count,"mode":"finite","state":"completed","expires_at":expires_at});
            ant3_storage::repositories::commands::insert_platform_command(
                tx, &format!("spawn:{key}"), &fingerprint, &response.to_string(),
            )?;
            Ok(response)
        })
    }
}
