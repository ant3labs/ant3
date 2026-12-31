//! Atomic transfer of a clarification-only Board Run to a public-lookup worker.

use crate::{PResult, fault};
use rusqlite::Transaction;
use serde_json::{Value, json};

pub struct TransferAnsweredLookupCommand<'a> {
    pub source_run: &'a str,
    pub task: &'a str,
    pub source_instance: &'a str,
    pub expected_source_snapshot: &'a str,
    pub preset_name: &'a str,
    pub preset_version: &'a str,
    pub target_snapshot: &'a str,
    pub prompt: &'a str,
    pub reason: &'a str,
    pub max_workers: usize,
    pub max_agents_per_root: usize,
    pub max_instances: usize,
    pub at: i64,
}

fn new_id() -> String {
    uuid::Uuid::new_v4().simple().to_string()
}

fn transfer(tx: &Transaction<'_>, command: &TransferAnsweredLookupCommand<'_>) -> PResult<Value> {
    crate::repositories::plugin_state::require_enabled(tx)?;
    let scope = crate::repositories::board::scope(tx, command.source_run)?
        .ok_or_else(|| fault(403, "board_run_not_authorized"))?;
    if scope.agent != command.source_instance {
        return Err(fault(409, "transfer_configuration_changed"));
    }
    let task = crate::repositories::board::task_base(tx, command.task)?
        .ok_or_else(|| fault(404, "board_task_not_found"))?;
    if task["run_id"] != command.source_run
        || task["state"] != "running"
        || task["collaboration"] != true
        || !task["parent_id"].is_null()
        || !task["result"].is_null()
    {
        return Err(fault(409, "board_transfer_not_available"));
    }
    if crate::repositories::board::clarification_answer(tx, command.source_run, command.task)?
        .is_none()
    {
        return Err(fault(409, "board_transfer_not_available"));
    }
    let source_snapshot =
        crate::repositories::board::instance_snapshot(tx, command.source_instance)?;
    if source_snapshot != command.expected_source_snapshot {
        return Err(fault(409, "transfer_configuration_changed"));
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
    if crate::repositories::fleets::quota_used(tx)? >= command.max_instances {
        return Err(fault(409, "instance_quota_exceeded"));
    }
    let (budget, reserved, spent, refunded) = crate::repositories::energy::balance(tx, root)?;
    if budget + refunded - spent - reserved <= 0 {
        return Err(fault(409, "energy_exhausted"));
    }
    crate::repositories::board::close_input_cursor(tx, command.source_run)?;
    crate::repositories::board::reset_for_transfer(tx, command.task)?;
    crate::repositories::events::append_tx(
        tx,
        "board.task_transferred",
        command.task,
        &json!({"source_run_id":command.source_run,"capability":"web.read","target":command.preset_name}),
        command.at,
    )?;
    let fleet = new_id();
    let agent = new_id();
    let run = new_id();
    crate::repositories::fleets::insert_active_fleet(
        tx,
        crate::repositories::fleets::FleetInsert {
            id: &fleet,
            name: command.preset_name,
            version: command.preset_version,
            snapshot: command.target_snapshot,
            mode: "finite",
            desired: 1,
            ttl: None,
            at: command.at,
        },
    )?;
    let (_ant_id, _ant_number) = crate::repositories::ants::acquire_ant_for_instance_tx(
        tx,
        &agent,
        command.preset_name,
        command.preset_version,
        command.at,
        false,
    )?;
    crate::repositories::fleets::insert_busy_instance(
        tx,
        &agent,
        &fleet,
        command.preset_name,
        command.preset_version,
        command.target_snapshot,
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
    crate::repositories::energy::balance(tx, root)?;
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
    let actual = crate::repositories::board::instance_snapshot(tx, &agent)?;
    if actual != command.target_snapshot {
        return Err(fault(409, "transfer_configuration_changed"));
    }
    crate::repositories::events::append_tx(
        tx,
        "run.transferred",
        command.source_run,
        &json!({"target":command.preset_name,"capability":"web.read","run_id":run}),
        command.at,
    )?;
    Ok(
        json!({"task_id":command.task,"instance_id":agent,"run_id":run,"fleet_id":fleet,"state":"awaiting_claim"}),
    )
}

impl crate::Database {
    pub fn transfer_answered_lookup(
        &self,
        command: TransferAnsweredLookupCommand<'_>,
    ) -> PResult<Value> {
        self.immediate_transaction(|tx| transfer(tx, &command))
    }
}
