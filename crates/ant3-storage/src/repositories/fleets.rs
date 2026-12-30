//! Fleet and operation read models owned by Storage.
use crate::{PResult, error::fault};
use rusqlite::{OptionalExtension, Transaction};
use serde_json::{Value, json};

pub fn quota_used(tx: &Transaction<'_>) -> PResult<usize> {
    Ok(tx.query_row(
        "SELECT (SELECT count(*) FROM instances WHERE state!='terminated') + (SELECT count(*) FROM fleet_slots s JOIN fleets f ON f.id=s.fleet_id LEFT JOIN instances i ON i.id=s.instance_id WHERE s.enabled=1 AND f.state NOT IN ('draining','terminated') AND (f.mode='maintain' OR s.fulfilled=0) AND (i.id IS NULL OR i.state='terminated'))",
        [],
        |row| row.get(0),
    )?)
}

pub fn retiree_ids(tx: &Transaction<'_>, fleet: &str) -> PResult<Vec<String>> {
    let mut statement = tx.prepare("SELECT i.id FROM instances i LEFT JOIN fleet_slots s ON s.instance_id=i.id AND s.fleet_id=i.fleet_id WHERE i.fleet_id=? AND i.state!='terminated' AND (s.enabled=0 OR s.instance_id IS NULL)")?;
    statement
        .query_map([fleet], |row| row.get(0))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(Into::into)
}

pub type ReconcileFleet = (
    String,
    String,
    String,
    String,
    String,
    String,
    Option<i64>,
    i64,
);
pub fn reconcile_fleets(tx: &Transaction<'_>) -> PResult<Vec<ReconcileFleet>> {
    let mut statement = tx.prepare("SELECT id,mode,state,snapshot,preset_name,preset_version,ttl_seconds,desired_count FROM fleets WHERE state!='terminated' ORDER BY created_at,rowid")?;
    statement
        .query_map([], |row| {
            Ok((
                row.get(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
                row.get(5)?,
                row.get(6)?,
                row.get(7)?,
            ))
        })?
        .collect::<Result<Vec<_>, _>>()
        .map_err(Into::into)
}

pub fn missing_slots(
    tx: &Transaction<'_>,
    fleet: &str,
    mode: &str,
    limit: usize,
) -> PResult<Vec<(i64, i64)>> {
    let mut statement = tx.prepare("SELECT s.slot,s.generation FROM fleet_slots s LEFT JOIN instances i ON i.id=s.instance_id WHERE s.fleet_id=? AND s.enabled=1 AND (i.id IS NULL OR i.state='terminated') AND (?='maintain' OR s.fulfilled=0) ORDER BY s.slot LIMIT ?")?;
    statement
        .query_map(rusqlite::params![fleet, mode, limit], |row| {
            Ok((row.get(0)?, row.get(1)?))
        })?
        .collect::<Result<Vec<_>, _>>()
        .map_err(Into::into)
}

pub fn update_slot(
    tx: &Transaction<'_>,
    fleet: &str,
    slot: i64,
    generation: i64,
    instance: &str,
) -> PResult<()> {
    tx.execute(
        "UPDATE fleet_slots SET generation=?,instance_id=?,fulfilled=1 WHERE fleet_id=? AND slot=?",
        rusqlite::params![generation, instance, fleet, slot],
    )?;
    Ok(())
}

pub fn reconcile_counts(tx: &Transaction<'_>, fleet: &str, mode: &str) -> PResult<(i64, i64, i64)> {
    let live: i64 = tx.query_row(
        "SELECT count(*) FROM instances WHERE fleet_id=? AND state!='terminated'",
        [fleet],
        |row| row.get(0),
    )?;
    let retiring: i64 = tx.query_row("SELECT count(*) FROM instances i LEFT JOIN fleet_slots s ON s.instance_id=i.id WHERE i.fleet_id=? AND i.state!='terminated' AND (s.enabled=0 OR s.instance_id IS NULL OR i.state='draining')", [fleet], |row| row.get(0))?;
    let unmet: i64 = tx.query_row("SELECT count(*) FROM fleet_slots s LEFT JOIN instances i ON i.id=s.instance_id WHERE s.fleet_id=? AND s.enabled=1 AND (s.fulfilled=0 OR (?='maintain' AND (i.id IS NULL OR i.state='terminated')))", rusqlite::params![fleet,mode], |row| row.get(0))?;
    Ok((live, retiring, unmet))
}

pub fn set_fleet_state(tx: &Transaction<'_>, fleet: &str, state: &str) -> PResult<()> {
    tx.execute(
        "UPDATE fleets SET state=? WHERE id=?",
        rusqlite::params![state, fleet],
    )?;
    Ok(())
}

pub fn live_instances(tx: &Transaction<'_>) -> PResult<usize> {
    Ok(tx.query_row(
        "SELECT count(*) FROM instances WHERE state!='terminated'",
        [],
        |row| row.get(0),
    )?)
}

pub fn fleet_ids(tx: &Transaction<'_>) -> PResult<Vec<String>> {
    let mut statement =
        tx.prepare("SELECT id FROM fleets ORDER BY created_at DESC,rowid DESC LIMIT 200")?;
    statement
        .query_map([], |row| row.get(0))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(Into::into)
}

pub fn operation_json(tx: &Transaction<'_>, id: &str) -> PResult<Value> {
    let body: String = tx
        .query_row(
            "SELECT json_object('id',operation_id,'fleet_id',operation_fleet_id,'kind',operation_kind,'revision',operation_revision,'target_count',operation_target_count,'state',operation_state,'created_at',operation_created_at,'started_at',operation_started_at,'finished_at',operation_finished_at) FROM commands WHERE operation_id=?",
            [id],
            |row| row.get(0),
        )
        .optional()?
        .ok_or_else(|| fault(404, "operation_not_found"))?;
    Ok(serde_json::from_str(&body)?)
}

pub fn fleet_json(tx: &Transaction<'_>, fleet: &str, details: bool) -> PResult<Value> {
    let body: String = tx
        .query_row(
            "SELECT json_object('id',id,'preset_name',preset_name,'preset_version',preset_version,'mode',mode,'desired_count',desired_count,'state',state,'revision',revision,'ttl_seconds',ttl_seconds,'created_at',created_at) FROM fleets WHERE id=?",
            [fleet],
            |row| row.get(0),
        )
        .optional()?
        .ok_or_else(|| fault(404, "fleet_not_found"))?;
    let mut value: Value = serde_json::from_str(&body)?;
    for (name, predicate) in [
        ("current_count", "state!='terminated'"),
        ("ready_count", "state='ready'"),
        ("busy_count", "state='busy'"),
        ("draining_count", "state='draining'"),
        ("terminated_count", "state='terminated'"),
    ] {
        let count: i64 = tx.query_row(
            &format!("SELECT count(*) FROM instances WHERE fleet_id=? AND {predicate}"),
            [fleet],
            |row| row.get(0),
        )?;
        value[name] = json!(count);
    }
    value["pending_operations"] = json!(tx.query_row(
        "SELECT count(*) FROM commands WHERE operation_fleet_id=? AND operation_state IN ('pending','running')",
        [fleet],
        |row| row.get::<_, i64>(0),
    )?);
    if !details {
        return Ok(value);
    }
    let mut slots = tx.prepare(
        "SELECT json_object('slot',s.slot,'generation',s.generation,'instance_id',s.instance_id,'enabled',json(CASE WHEN s.enabled=1 THEN 'true' ELSE 'false' END),'fulfilled',json(CASE WHEN s.fulfilled=1 THEN 'true' ELSE 'false' END),'state',i.state) FROM fleet_slots s LEFT JOIN instances i ON i.id=s.instance_id WHERE s.fleet_id=? ORDER BY s.slot",
    )?;
    value["slots"] = Value::Array(
        slots
            .query_map([fleet], |row| row.get::<_, String>(0))?
            .map(|row| Ok(serde_json::from_str(&row?)?))
            .collect::<PResult<Vec<_>>>()?,
    );
    let mut operations = tx.prepare(
        "SELECT operation_id FROM commands WHERE operation_fleet_id=? ORDER BY operation_created_at DESC,operation_order DESC LIMIT 20",
    )?;
    let ids = operations
        .query_map([fleet], |row| row.get::<_, String>(0))?
        .collect::<Result<Vec<_>, _>>()?;
    value["operations"] = Value::Array(
        ids.iter()
            .map(|id| operation_json(tx, id))
            .collect::<PResult<Vec<_>>>()?,
    );
    Ok(value)
}

pub fn fleet_state(tx: &Transaction<'_>, fleet: &str) -> PResult<Option<(String, i64)>> {
    Ok(tx
        .query_row(
            "SELECT state,revision FROM fleets WHERE id=?",
            [fleet],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?)
}

pub fn preset_retired(tx: &Transaction<'_>, fleet: &str) -> PResult<bool> {
    Ok(tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM fleets f JOIN presets p ON p.name=f.preset_name AND p.version=f.preset_version WHERE f.id=? AND p.retired=1)",
        [fleet],
        |row| row.get(0),
    )?)
}

pub fn operation_active(tx: &Transaction<'_>, fleet: &str) -> PResult<bool> {
    Ok(tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM commands WHERE operation_fleet_id=? AND operation_state IN ('pending','running'))",
        [fleet],
        |row| row.get(0),
    )?)
}

pub fn enable_slots(tx: &Transaction<'_>, fleet: &str, count: usize) -> PResult<()> {
    tx.execute(
        "UPDATE fleet_slots SET enabled=0 WHERE fleet_id=? AND slot>=?",
        rusqlite::params![fleet, count],
    )?;
    for slot in 0..count {
        tx.execute(
            "INSERT INTO fleet_slots(fleet_id,slot,generation,enabled,fulfilled) VALUES(?,?,0,1,0) ON CONFLICT(fleet_id,slot) DO UPDATE SET enabled=1,fulfilled=CASE WHEN fleet_slots.enabled=0 THEN 0 ELSE fleet_slots.fulfilled END",
            rusqlite::params![fleet, slot],
        )?;
    }
    Ok(())
}

pub fn supersede_operations(tx: &Transaction<'_>, fleet: &str, at: i64) -> PResult<usize> {
    Ok(tx.execute(
        "UPDATE commands SET operation_state='superseded',operation_finished_at=? WHERE operation_fleet_id=? AND operation_state IN ('pending','running')",
        rusqlite::params![at, fleet],
    )?)
}

pub fn set_intent(tx: &Transaction<'_>, fleet: &str, count: usize, state: &str) -> PResult<()> {
    tx.execute(
        "UPDATE fleets SET desired_count=?,state=?,revision=revision+1 WHERE id=?",
        rusqlite::params![count, state, fleet],
    )?;
    Ok(())
}

pub fn clear_unfulfilled_slots(tx: &Transaction<'_>, fleet: &str) -> PResult<()> {
    tx.execute(
        "UPDATE fleet_slots SET fulfilled=0 WHERE fleet_id=? AND enabled=1 AND (instance_id IS NULL OR instance_id IN (SELECT id FROM instances WHERE state IN ('terminated','draining')))",
        [fleet],
    )?;
    Ok(())
}

pub fn desired_count(tx: &Transaction<'_>, fleet: &str) -> PResult<i64> {
    Ok(tx.query_row(
        "SELECT desired_count FROM fleets WHERE id=?",
        [fleet],
        |row| row.get(0),
    )?)
}

pub struct OperationCommand<'a> {
    pub command: &'a str,
    pub fingerprint: &'a str,
    pub response: &'a str,
    pub operation_id: &'a str,
    pub fleet: &'a str,
    pub kind: &'a str,
    pub revision: i64,
    pub target: i64,
    pub at: i64,
}

pub struct FleetActionCommand<'a> {
    pub fleet: &'a str,
    pub action: &'a str,
    pub expected_revision: i64,
    pub count: Option<usize>,
    pub key: &'a str,
    pub fingerprint: &'a str,
    pub max_instances: usize,
    pub at: i64,
}

pub struct FleetCreateCommand<'a> {
    pub preset_name: &'a str,
    pub preset_version: &'a str,
    pub count: usize,
    pub mode: &'a str,
    pub ttl_seconds: Option<u64>,
    pub snapshot: &'a str,
    pub key: &'a str,
    pub fingerprint: &'a str,
    pub max_instances: usize,
    pub wandering: bool,
    pub wandering_target: Option<usize>,
    pub at: i64,
}

pub struct SpawnFleetCommand<'a> {
    pub preset_name: &'a str,
    pub preset_version: &'a str,
    pub count: usize,
    pub ttl_seconds: Option<u64>,
    pub snapshot: &'a str,
    pub key: &'a str,
    pub fingerprint: &'a str,
    pub max_instances: usize,
    pub at: i64,
}

fn require_active_preset_tx(tx: &Transaction<'_>, name: &str, version: &str) -> PResult<()> {
    let active = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM presets WHERE name=? AND version=? AND retired=0)",
        rusqlite::params![name, version],
        |row| row.get::<_, bool>(0),
    )?;
    if !active {
        return Err(fault(404, "preset_not_found"));
    }
    Ok(())
}

impl crate::Database {
    pub fn spawn_fleet(&self, input: SpawnFleetCommand<'_>) -> PResult<Value> {
        self.immediate_transaction(|tx| {
            let command = format!("spawn:{}", input.key);
            if let Some((old, response)) =
                crate::repositories::commands::command_response(tx, "platform", &command)?
            {
                if old != input.fingerprint {
                    return Err(crate::fault(409, "idempotency_conflict"));
                }
                return Ok(serde_json::from_str(&response)?);
            }
            require_active_preset_tx(tx, input.preset_name, input.preset_version)?;
            crate::repositories::lifecycle::reconcile_tx(tx, input.at)?;
            if quota_used(tx)? + input.count > input.max_instances {
                return Err(crate::fault(409, "instance_quota_exceeded"));
            }
            let fleet = uuid::Uuid::new_v4().simple().to_string();
            insert_active_fleet(
                tx,
                FleetInsert {
                    id: &fleet,
                    name: input.preset_name,
                    version: input.preset_version,
                    snapshot: input.snapshot,
                    mode: "finite",
                    desired: input.count,
                    ttl: input.ttl_seconds,
                    at: input.at,
                },
            )?;
            let expires_at = input.ttl_seconds.map(|ttl| input.at + (ttl * 1000) as i64);
            let mut ids = Vec::with_capacity(input.count);
            for slot in 0..input.count {
                let agent = uuid::Uuid::new_v4().simple().to_string();
                insert_ready_instance(
                    tx,
                    ReadyInstance {
                        id: &agent,
                        fleet: &fleet,
                        name: input.preset_name,
                        version: input.preset_version,
                        snapshot: input.snapshot,
                        created_at: input.at,
                        expires_at,
                        slot,
                    },
                )?;
                insert_fulfilled_slot(tx, &fleet, slot, &agent)?;
                crate::repositories::events::append_tx(
                    tx,
                    "instance.created",
                    &agent,
                    &serde_json::json!({"fleet_id":fleet}),
                    input.at,
                )?;
                ids.push(agent);
            }
            let response = serde_json::json!({
                "fleet_id":fleet,
                "instance_ids":ids,
                "count":input.count,
                "mode":"finite",
                "state":"completed",
                "expires_at":expires_at
            });
            crate::repositories::commands::insert_platform_command(
                tx,
                &command,
                input.fingerprint,
                &response.to_string(),
            )?;
            Ok(response)
        })
    }

    pub fn fleet_template(&self, name: &str, version: &str) -> PResult<Option<String>> {
        self.transaction(|tx| fleet_template(tx, name, version))
    }

    pub fn create_fleet(&self, input: FleetCreateCommand<'_>) -> PResult<Value> {
        self.immediate_transaction(|tx| {
            let command = format!("fleet-create:{}", input.key);
            if let Some((old, response)) =
                crate::repositories::commands::command_response(tx, "platform", &command)?
            {
                if old != input.fingerprint {
                    return Err(crate::fault(409, "idempotency_conflict"));
                }
                return Ok(serde_json::from_str(&response)?);
            }
            require_active_preset_tx(tx, input.preset_name, input.preset_version)?;
            crate::repositories::lifecycle::reconcile_tx(tx, input.at)?;
            if quota_used(tx)? + input.count > input.max_instances {
                return Err(crate::fault(409, "instance_quota_exceeded"));
            }
            let fleet = uuid::Uuid::new_v4().simple().to_string();
            insert_fleet(
                tx,
                FleetInsert {
                    id: &fleet,
                    name: input.preset_name,
                    version: input.preset_version,
                    snapshot: input.snapshot,
                    mode: input.mode,
                    desired: input.count,
                    ttl: input.ttl_seconds,
                    at: input.at,
                },
            )?;
            if input.wandering {
                tx.execute("UPDATE fleets SET wandering=1 WHERE id=?", [&fleet])?;
            }
            enable_slots(tx, &fleet, input.count)?;
            crate::repositories::events::append_tx(
                tx,
                "fleet.created",
                &fleet,
                &serde_json::json!({"desired_count":input.count,"mode":input.mode}),
                input.at,
            )?;
            let operation_id = uuid::Uuid::new_v4().simple().to_string();
            let response = serde_json::json!({
                "operation_id":operation_id,
                "fleet_id":fleet,
                "revision":1,
                "desired_count":input.count,
                "state":"pending",
                "links":{
                    "operation":format!("/api/v1/operations/{operation_id}"),
                    "fleet":format!("/api/v1/agent-fleets/{fleet}")
                }
            });
            insert_operation_command(
                tx,
                OperationCommand {
                    command: &command,
                    fingerprint: input.fingerprint,
                    response: &response.to_string(),
                    operation_id: &operation_id,
                    fleet: &fleet,
                    kind: "create",
                    revision: 1,
                    target: input.count as i64,
                    at: input.at,
                },
            )?;
            crate::repositories::events::append_tx(
                tx,
                "operation.accepted",
                &operation_id,
                &serde_json::json!({"fleet_id":fleet,"kind":"create","revision":1,"wandering":input.wandering}),
                input.at,
            )?;
            if let Some(target) = input.wandering_target {
                crate::repositories::events::append_tx(
                    tx,
                    "swarm.peer_spawned",
                    &fleet,
                    &serde_json::json!({"preset_name":input.preset_name,"target":target}),
                    input.at,
                )?;
            }
            Ok(response)
        })
    }

    pub fn apply_fleet_action(&self, input: FleetActionCommand<'_>) -> PResult<Value> {
        self.immediate_transaction(|tx| {
            let command = format!("fleet-action:{}:{}", input.fleet, input.key);
            if let Some((old, response)) =
                crate::repositories::commands::command_response(tx, "platform", &command)?
            {
                if old != input.fingerprint {
                    return Err(crate::fault(409, "idempotency_conflict"));
                }
                return Ok(serde_json::from_str(&response)?);
            }
            let (state, revision) = fleet_state(tx, input.fleet)?
                .ok_or_else(|| crate::fault(404, "fleet_not_found"))?;
            if input.action == "scale" && preset_retired(tx, input.fleet)? {
                return Err(crate::fault(410, "preset_retired"));
            }
            if revision != input.expected_revision {
                return Err(crate::fault(409, "fleet_revision_conflict"));
            }
            if ["draining", "terminated"].contains(&state.as_str()) {
                return Err(crate::fault(409, "fleet_terminal"));
            }
            let active = operation_active(tx, input.fleet)?;
            if active && input.action != "terminate" {
                return Err(crate::fault(409, "fleet_operation_in_progress"));
            }
            if active {
                supersede_operations(tx, input.fleet, input.at)?;
                crate::repositories::events::append_tx(
                    tx,
                    "fleet.operations_superseded",
                    input.fleet,
                    &serde_json::json!({"reason":"terminate"}),
                    input.at,
                )?;
            }
            let count = if input.action == "terminate" {
                0
            } else {
                input.count.ok_or_else(|| crate::fault(400, "invalid_fleet_action"))?
            };
            let next = if input.action == "terminate" { "draining" } else { "provisioning" };
            set_intent(tx, input.fleet, count, next)?;
            enable_slots(tx, input.fleet, count)?;
            if input.action == "scale" {
                clear_unfulfilled_slots(tx, input.fleet)?;
            }
            for agent in retiree_ids(tx, input.fleet)? {
                crate::repositories::lifecycle::drain_tx(tx, &agent, false, input.at)?;
            }
            if quota_used(tx)? > input.max_instances {
                return Err(crate::fault(409, "instance_quota_exceeded"));
            }
            crate::repositories::events::append_tx(
                tx,
                "fleet.intent_changed",
                input.fleet,
                &serde_json::json!({"desired_count":count,"state":next,"revision":revision+1}),
                input.at,
            )?;
            let operation_id = uuid::Uuid::new_v4().simple().to_string();
            let target = desired_count(tx, input.fleet)?;
            let response = serde_json::json!({
                "operation_id":operation_id,
                "fleet_id":input.fleet,
                "revision":revision + 1,
                "desired_count":target,
                "state":"pending",
                "links":{
                    "operation":format!("/api/v1/operations/{operation_id}"),
                    "fleet":format!("/api/v1/agent-fleets/{}", input.fleet)
                }
            });
            insert_operation_command(
                tx,
                OperationCommand {
                    command: &command,
                    fingerprint: input.fingerprint,
                    response: &response.to_string(),
                    operation_id: &operation_id,
                    fleet: input.fleet,
                    kind: input.action,
                    revision: revision + 1,
                    target,
                    at: input.at,
                },
            )?;
            crate::repositories::events::append_tx(
                tx,
                "operation.accepted",
                &operation_id,
                &serde_json::json!({"fleet_id":input.fleet,"kind":input.action,"revision":revision+1}),
                input.at,
            )?;
            Ok(response)
        })
    }
}

pub fn insert_operation_command(tx: &Transaction<'_>, input: OperationCommand<'_>) -> PResult<()> {
    tx.execute(
        "INSERT INTO commands(scope,key,fingerprint,response,operation_id,operation_fleet_id,
            operation_kind,operation_revision,operation_target_count,operation_state,operation_created_at,operation_order)
         VALUES('platform',?,?,?,?,?,?,?,?,'pending',?,(SELECT coalesce(max(operation_order),0)+1 FROM commands WHERE operation_order IS NOT NULL))",
        rusqlite::params![input.command, input.fingerprint, input.response, input.operation_id, input.fleet, input.kind, input.revision, input.target, input.at],
    )?;
    Ok(())
}

pub fn fleet_template(tx: &Transaction<'_>, name: &str, version: &str) -> PResult<Option<String>> {
    Ok(tx
        .query_row(
            "SELECT body FROM presets WHERE name=? AND version=? AND retired=0",
            rusqlite::params![name, version],
            |row| row.get(0),
        )
        .optional()?)
}

pub struct FleetInsert<'a> {
    pub id: &'a str,
    pub name: &'a str,
    pub version: &'a str,
    pub snapshot: &'a str,
    pub mode: &'a str,
    pub desired: usize,
    pub ttl: Option<u64>,
    pub at: i64,
}

pub fn insert_fleet(tx: &Transaction<'_>, input: FleetInsert<'_>) -> PResult<()> {
    tx.execute(
        "INSERT INTO fleets(id,preset_name,preset_version,snapshot,mode,desired_count,state,revision,ttl_seconds,created_at) VALUES(?,?,?,?,?,?,'provisioning',1,?,?)",
        rusqlite::params![input.id, input.name, input.version, input.snapshot, input.mode, input.desired, input.ttl, input.at],
    )?;
    Ok(())
}

pub fn insert_active_fleet(tx: &Transaction<'_>, input: FleetInsert<'_>) -> PResult<()> {
    tx.execute(
        "INSERT INTO fleets(id,preset_name,preset_version,snapshot,mode,desired_count,state,revision,ttl_seconds,created_at) VALUES(?,?,?,?,?,?,'active',1,?,?)",
        rusqlite::params![input.id,input.name,input.version,input.snapshot,input.mode,input.desired,input.ttl,input.at],
    )?;
    Ok(())
}

pub struct ReadyInstance<'a> {
    pub id: &'a str,
    pub fleet: &'a str,
    pub name: &'a str,
    pub version: &'a str,
    pub snapshot: &'a str,
    pub created_at: i64,
    pub expires_at: Option<i64>,
    pub slot: usize,
}

pub fn insert_ready_instance(tx: &Transaction<'_>, input: ReadyInstance<'_>) -> PResult<()> {
    tx.execute(
        "INSERT INTO instances(id,fleet_id,preset_name,preset_version,state,snapshot,created_at,expires_at,slot,generation) VALUES(?,?,?,?,'ready',?,?,?,?,1)",
        rusqlite::params![input.id, input.fleet, input.name, input.version, input.snapshot, input.created_at, input.expires_at, input.slot],
    )?;
    Ok(())
}

pub fn insert_busy_instance(
    tx: &Transaction<'_>,
    id: &str,
    fleet: &str,
    name: &str,
    version: &str,
    snapshot: &str,
    at: i64,
) -> PResult<()> {
    tx.execute(
        "INSERT INTO instances(id,fleet_id,preset_name,preset_version,state,snapshot,created_at,slot,generation) VALUES(?,?,?,?,'busy',?,?,0,1)",
        rusqlite::params![id, fleet, name, version, snapshot, at],
    )?;
    Ok(())
}

pub fn insert_fulfilled_slot(
    tx: &Transaction<'_>,
    fleet: &str,
    slot: usize,
    instance: &str,
) -> PResult<()> {
    tx.execute(
        "INSERT INTO fleet_slots(fleet_id,slot,generation,enabled,fulfilled,instance_id) VALUES(?,?,1,1,1,?)",
        rusqlite::params![fleet, slot, instance],
    )?;
    Ok(())
}

/// Snapshot of fleet slot/instance counts handed to Platform's state-machine rule.
pub struct FleetReconcileSnapshot<'a> {
    pub mode: &'a str,
    pub state: &'a str,
    pub desired: i64,
    pub live: i64,
    pub retiring: i64,
    pub unmet: i64,
}

/// Pure transition outcome returned by Platform's fleet state-machine rule.
pub struct FleetReconcileDecision {
    pub next_state: &'static str,
    pub complete_operations: bool,
}

impl crate::Database {
    /// Atomically reconcile fleets inside one SQLite write transaction while delegating
    /// slot replenishment eligibility and state transition decisions to Platform.
    pub fn reconcile_fleets_with<FReplenish, FDecide>(
        &self,
        max_new: usize,
        at: i64,
        should_replenish: FReplenish,
        decide: FDecide,
    ) -> PResult<()>
    where
        FReplenish: Fn(&str) -> bool,
        FDecide: Fn(FleetReconcileSnapshot<'_>) -> FleetReconcileDecision,
    {
        self.immediate_transaction(|tx| {
            crate::repositories::lifecycle::reconcile_tx(tx, at)?;
            let rows = reconcile_fleets(tx)?;
            let mut remaining = max_new;
            for (fleet, mode, state, snapshot, name, version, ttl, desired) in rows {
                crate::repositories::commands::set_operation_running(tx, &fleet, at)?;
                for agent in retiree_ids(tx, &fleet)? {
                    crate::repositories::lifecycle::drain_tx(tx, &agent, false, at)?;
                }
                if should_replenish(&state) {
                    let missing = missing_slots(tx, &fleet, &mode, remaining)?;
                    for (slot, generation) in missing {
                        let agent = uuid::Uuid::new_v4().simple().to_string();
                        let generation = generation + 1;
                        let expires_at = ttl.map(|seconds| at + seconds * 1000);
                        insert_ready_instance(
                            tx,
                            ReadyInstance {
                                id: &agent,
                                fleet: &fleet,
                                name: &name,
                                version: &version,
                                snapshot: &snapshot,
                                created_at: at,
                                expires_at,
                                slot: slot as usize,
                            },
                        )?;
                        update_slot(tx, &fleet, slot, generation, &agent)?;
                        crate::repositories::events::append_tx(
                            tx,
                            "instance.created",
                            &agent,
                            &serde_json::json!({"fleet_id":fleet,"slot":slot,"generation":generation}),
                            at,
                        )?;
                        remaining = remaining.saturating_sub(1);
                    }
                }
                let (live, retiring, unmet) = reconcile_counts(tx, &fleet, &mode)?;
                let decision = decide(FleetReconcileSnapshot {
                    mode: &mode,
                    state: &state,
                    desired,
                    live,
                    retiring,
                    unmet,
                });
                if state != decision.next_state {
                    set_fleet_state(tx, &fleet, decision.next_state)?;
                    crate::repositories::events::append_tx(
                        tx,
                        "fleet.reconciled",
                        &fleet,
                        &serde_json::json!({"from":state,"to":decision.next_state,"current_count":live,"desired_count":desired}),
                        at,
                    )?;
                }
                if decision.complete_operations {
                    let changed = crate::repositories::commands::complete_fleet_operations(tx, &fleet, at)?;
                    if changed > 0 {
                        crate::repositories::events::append_tx(
                            tx,
                            "fleet.operation_completed",
                            &fleet,
                            &serde_json::json!({"state":decision.next_state}),
                            at,
                        )?;
                    }
                }
            }
            Ok(())
        })
    }

    pub fn fleet_capacity(&self) -> PResult<(usize, usize)> {
        let connection = self.lock()?;
        let reserved: usize = connection.query_row(
            "SELECT (SELECT count(*) FROM instances WHERE state!='terminated') + (SELECT count(*) FROM fleet_slots s JOIN fleets f ON f.id=s.fleet_id LEFT JOIN instances i ON i.id=s.instance_id WHERE s.enabled=1 AND f.state NOT IN ('draining','terminated') AND (f.mode='maintain' OR s.fulfilled=0) AND (i.id IS NULL OR i.state='terminated'))",
            [],
            |row| row.get(0),
        )?;
        let active: usize = connection.query_row(
            "SELECT count(*) FROM instances WHERE state!='terminated'",
            [],
            |row| row.get(0),
        )?;
        Ok((reserved, active))
    }

    pub fn fleet(&self, fleet: &str) -> PResult<Value> {
        self.read_transaction(|tx| fleet_json(tx, fleet, true))
    }

    pub fn fleets(&self) -> PResult<Vec<Value>> {
        self.transaction(|tx| {
            let ids = fleet_ids(tx)?;
            ids.iter().map(|id| fleet_json(tx, id, false)).collect()
        })
    }

    pub fn operation(&self, id: &str) -> PResult<Value> {
        self.read_transaction(|tx| operation_json(tx, id))
    }
}
