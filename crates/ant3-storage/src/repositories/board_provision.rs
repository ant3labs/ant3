//! Atomic Board routing and first Run creation.

use super::routing::{RouteAttempt, accept_tx};
use crate::{PResult, fault};
use rusqlite::Transaction;
use serde_json::{Value, json};

pub struct RoutingSelection<'a> {
    pub attempt: RouteAttempt,
    pub evidence: &'a Value,
}

pub struct ProvisionBoardTaskCommand<'a> {
    pub task: &'a str,
    pub expected_created_at: i64,
    pub preset_name: &'a str,
    pub preset_version: &'a str,
    pub reason: &'a str,
    pub snapshot: &'a str,
    pub prompt: &'a str,
    pub max_workers: usize,
    pub max_agents_per_root: usize,
    pub max_instances: usize,
    pub at: i64,
    pub routing: Option<RoutingSelection<'a>>,
}

fn new_id() -> String {
    uuid::Uuid::new_v4().simple().to_string()
}

pub fn provision_in_tx(
    tx: &Transaction<'_>,
    command: &ProvisionBoardTaskCommand<'_>,
) -> PResult<Value> {
    crate::repositories::plugin_state::require_enabled(tx)?;
    if command.reason.len() > 512 {
        return Err(fault(400, "invalid_board_route"));
    }
    let task = crate::repositories::board::task_base(tx, command.task)?
        .ok_or_else(|| fault(404, "board_task_not_found"))?;
    if task["created_at"] != command.expected_created_at {
        return Err(fault(409, "board_task_changed"));
    }
    if task["state"] != "pending" || task["route_state"] != "unassigned" {
        return Err(fault(409, "board_task_not_routable"));
    }
    if let Some(routing) = &command.routing {
        accept_tx(tx, command.task, routing.attempt, crate::now())?;
        if !routing.evidence.is_null() {
            crate::repositories::events::append_tx(
                tx,
                "board.routing_decided",
                command.task,
                routing.evidence,
                command.at,
            )?;
        }
    }
    crate::repositories::lifecycle::reconcile_tx(tx, command.at)?;
    let active: usize = tx.query_row(
        "SELECT count(*) FROM board_members a JOIN runs r ON r.id=a.run_id WHERE r.state IN ('queued','running','waiting')",
        [],
        |row| row.get(0),
    )?;
    if active >= command.max_workers {
        return Err(fault(409, "board_worker_capacity"));
    }
    let root = task["root_id"]
        .as_str()
        .ok_or_else(|| fault(500, "invalid_board_task"))?;
    let root_active: usize = tx.query_row(
        "SELECT count(*) FROM board_members a JOIN runs r ON r.id=a.run_id WHERE a.root_id=? AND r.state IN ('queued','running','waiting')",
        [root],
        |row| row.get(0),
    )?;
    if root_active >= command.max_agents_per_root {
        return Err(fault(409, "board_root_worker_capacity"));
    }
    let used = crate::repositories::fleets::quota_used(tx)?;
    if used >= command.max_instances {
        return Err(fault(409, "instance_quota_exceeded"));
    }
    let (budget, reserved, spent, refunded) = crate::repositories::energy::balance(tx, root)?;
    if budget + refunded - spent - reserved <= 0 {
        return Err(fault(409, "energy_exhausted"));
    }

    let fleet = new_id();
    let agent = new_id();
    let run = new_id();
    let (_ant_id, _ant_number) = crate::repositories::ants::acquire_ant_for_instance_tx(
        tx,
        &agent,
        command.preset_name,
        command.preset_version,
        command.at,
        false,
    )?;
    crate::repositories::fleets::insert_active_fleet(
        tx,
        crate::repositories::fleets::FleetInsert {
            id: &fleet,
            name: command.preset_name,
            version: command.preset_version,
            snapshot: command.snapshot,
            mode: "finite",
            desired: 1,
            ttl: None,
            at: command.at,
        },
    )?;
    crate::repositories::fleets::insert_busy_instance(
        tx,
        &agent,
        &fleet,
        command.preset_name,
        command.preset_version,
        command.snapshot,
        command.at,
    )?;
    crate::repositories::fleets::insert_fulfilled_slot(tx, &fleet, 0, &agent)?;
    crate::repositories::direct::insert_run_tx(tx, &run, &agent, command.prompt, command.at)?;
    crate::repositories::board_transitions::invite_member(
        tx,
        &agent,
        root,
        command.task,
        &run,
        command.at,
    )?;
    crate::repositories::board::set_route(
        tx,
        command.task,
        command.preset_name,
        command.preset_version,
        command.reason,
    )?;
    crate::repositories::events::append_tx(
        tx,
        "instance.created",
        &agent,
        &json!({"fleet_id":fleet,"board_root_id":root}),
        command.at,
    )?;
    crate::repositories::events::append_tx(
        tx,
        "board.task_routed",
        command.task,
        &json!({"preset_name":command.preset_name,"preset_version":command.preset_version,"reason":command.reason,"instance_id":agent,"run_id":run}),
        command.at,
    )?;
    crate::repositories::events::append_tx(
        tx,
        "run.queued",
        &run,
        &json!({"instance_id":agent,"board_task_id":command.task}),
        command.at,
    )?;
    Ok(json!({
        "task_id": command.task,
        "instance_id": agent,
        "run_id": run,
        "fleet_id": fleet,
        "state": "awaiting_claim"
    }))
}

impl crate::Database {
    pub fn provision_board_task(&self, command: ProvisionBoardTaskCommand<'_>) -> PResult<Value> {
        self.immediate_transaction(|tx| provision_in_tx(tx, &command))
    }
}
