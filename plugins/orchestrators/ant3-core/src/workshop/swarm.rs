//! Collaboration opportunity and convergence policy.
use crate::protocol::board::SwarmAction;
use crate::{board::PublishInput};
use ant3_plugin_api::error::{PResult, fault};
use serde_json::{Value, json};

pub fn gap_key(key: &str) -> PResult<String> {
    let key = key.trim().to_lowercase();
    if key.is_empty() || key.len() > ant3_plugin_api::identity::IDENTIFIER_BYTES {
        return Err(fault(400, "invalid_gap_key"));
    }
    Ok(key)
}

pub fn open_allowed(
    gap: &str,
    ledger: &Value,
    assists: &[Value],
    count: usize,
    budget: &Value,
) -> PResult<()> {
    let areas = ledger["areas"].as_array().unwrap();
    if let Some(area) = areas.iter().find(|area| area["key"] == gap) {
        if matches!(area["status"].as_str(), Some("limited" | "supported")) {
            return Err(fault(409, "coverage_reopen_required"));
        }
    } else if areas.len() >= crate::limits::BOARD_SPLIT_CHILDREN {
        return Err(fault(409, "coverage_capacity_exhausted"));
    }
    if assists
        .iter()
        .any(|a| a["key"] == gap && a["taken_by"].is_string())
    {
        return Err(fault(409, "assist_in_progress"));
    }
    if count >= crate::limits::BOARD_SPLIT_CHILDREN
        || budget["remaining_energy"].as_i64().unwrap_or(0) <= 0
        || budget["estimated_child_capacity"] == 0
    {
        return Err(fault(409, "swarm_budget_exhausted"));
    }
    Ok(())
}

pub fn validate_action(action: &SwarmAction, owner: bool, view: &Value) -> PResult<()> {
    if matches!(action, SwarmAction::Challenge { .. }) {
        return Ok(());
    }
    if view["can_recruit"] != true {
        return Err(fault(409, "swarm_closed_or_split"));
    }
    match action {
        SwarmAction::Assess { .. } if !owner => Err(fault(409, "coverage_goal_owner_required")),
        SwarmAction::Converge { reason }
            if !owner
                || view["coverage"].is_null()
                || reason.trim().is_empty()
                || reason.len() > crate::limits::TASK_PROGRESS_BYTES =>
        {
            Err(fault(409, "swarm_goal_owner_and_reason_required"))
        }
        _ => Ok(()),
    }
}

pub fn unresolved_convergence(view: &Value) -> Option<Value> {
    (!view["coverage"]["unresolved"].as_array().unwrap().is_empty()).then(||json!({"converged":false,"coverage":view["coverage"],
        "next_action":"Assess unresolved keys with specific evidence or documented limits before converging."}))
}

pub fn contribution(title: &str, instructions: &str, acceptance: &str) -> PublishInput {
    PublishInput {
        title: title.into(),
        instructions: instructions.into(),
        acceptance: acceptance.into(),
        verification: None,
        energy_budget: None,
    }
}

pub fn settled_count(items: &[Value]) -> usize {
    items
        .iter()
        .filter(|item| {
            !matches!(
                item["state"].as_str(),
                Some("running" | "pending" | "waiting")
            )
        })
        .count()
}

pub fn should_retry_coverage(ledger: &Value, energy: i64, retried: bool) -> bool {
    !ledger["unresolved"].as_array().unwrap().is_empty() && energy > 0 && !retried
}

pub fn should_wake(
    done: usize,
    total: usize,
    previous: usize,
    closing: bool,
    changed: bool,
) -> bool {
    done == total || (!closing && (done > previous || changed))
}
