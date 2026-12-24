//! Board decisions over snapshots collected under the host write transaction.
use crate::{
    board::{PublishInput, ReviewDecision, ReviewInput, SplitInput},
    collaboration::ReviewLevel,
};
use ant3_plugin_api::error::{PResult, fault};
use serde_json::{Value, json};

pub fn publication(input: &PublishInput) -> PResult<(PublishInput, bool)> {
    let mut publication = input.clone();
    let automatic =
        input.uses_automatic_title() && input.title.len() <= crate::limits::TASK_TITLE_BYTES;
    if automatic {
        publication.title = input.automatic_title(None);
    }
    publication.validate()?;
    Ok((publication, automatic))
}

pub fn root_review_level(
    collaboration: bool,
    level: ReviewLevel,
    input: &PublishInput,
) -> PResult<ReviewLevel> {
    if !collaboration && input.verification.is_some() {
        return Err(fault(409, "verification_requires_collaboration"));
    }
    Ok(if collaboration {
        level
    } else {
        ReviewLevel::L1
    })
}

pub fn initial_state(source: Option<&str>) -> &'static str {
    if source.is_some() {
        "staged"
    } else {
        "pending"
    }
}

pub fn existing_claim(scope: &Value, task_id: &str) -> PResult<bool> {
    if scope["handoff"] == true {
        return Err(fault(403, "handoff_cannot_claim_task"));
    }
    if let Some(claimed) = scope["claimed_task_id"].as_str() {
        if claimed == task_id {
            return Ok(true);
        }
        return Err(fault(409, "board_run_already_claimed"));
    }
    Ok(false)
}

pub fn validate_claim(scope: &Value, task: &Value) -> PResult<()> {
    if task["root_id"] != scope["root_id"] {
        return Err(fault(403, "board_task_outside_scope"));
    }
    if task["preset_name"] != scope["preset_name"]
        || task["preset_version"] != scope["preset_version"]
    {
        return Err(fault(403, "board_preset_mismatch"));
    }
    Ok(())
}

pub fn self_selected(task: &Value, run: &str) -> bool {
    task["state"] == "running" && task["run_id"] == run && task["route_state"] == "self-selected"
}

pub fn validate_split(
    input: &SplitInput,
    portable: &[usize],
    sources: &[(usize, String)],
    requirements: &[(usize, Vec<String>)],
) -> PResult<()> {
    if input.tasks.is_empty() || input.tasks.len() > crate::limits::BOARD_SPLIT_CHILDREN {
        return Err(fault(400, "invalid_board_split"));
    }
    if input
        .optional_tasks
        .iter()
        .any(|index| *index >= input.tasks.len())
        || input
            .optional_tasks
            .iter()
            .collect::<std::collections::BTreeSet<_>>()
            .len()
            != input.optional_tasks.len()
    {
        return Err(fault(400, "invalid_optional_task_index"));
    }
    if portable.iter().any(|index| *index >= input.tasks.len())
        || requirements.iter().any(|(idx, _)| {
            *idx >= input.tasks.len() || sources.iter().any(|(source, _)| source == idx)
        })
    {
        return Err(fault(400, "invalid_portable_task_index"));
    }
    for task in &input.tasks {
        task.validate()?;
    }
    Ok(())
}

pub fn split_depth(task: &Value, run: &str) -> PResult<usize> {
    if task["state"] != "running" || task["run_id"] != run {
        return Err(fault(409, "board_claim_not_owned"));
    }
    if task["workshop"]["mode"] == "swarm" {
        return Err(fault(409, "swarm_already_active"));
    }
    let depth = task["depth"].as_u64().unwrap_or(0) as usize;
    if depth >= crate::limits::BOARD_SPLIT_DEPTH {
        return Err(fault(409, "board_depth_limit"));
    }
    Ok(depth)
}

pub fn split_budget(
    available: i64,
    average: Option<i64>,
    pending: i64,
    depth: i64,
    fallback: i64,
) -> Value {
    let cost = average.filter(|cost| *cost > 0).unwrap_or(fallback.max(1));
    let headroom = (available.max(0) / cost - pending - depth - 1)
        .clamp(0, crate::limits::BOARD_SPLIT_CHILDREN as i64);
    json!({"remaining_energy":available,"mean_run_energy":average,"estimated_child_capacity":headroom})
}

pub struct ReviewPlan<'a> {
    pub accepting: bool,
    pub withdrawing_rejection: bool,
    pub result: &'a Value,
    pub decision: &'static str,
}

pub fn review<'a>(task: &'a Value, input: &ReviewInput) -> PResult<ReviewPlan<'a>> {
    if !task["parent_id"].is_null() {
        return Err(fault(409, "board_review_root_required"));
    }
    let accepting = input.decision == ReviewDecision::Accepted;
    if accepting && task["state"] == "completed" && task["review_state"].is_null() {
        return Err(fault(409, "board_review_not_requested"));
    }
    let withdrawing_rejection = accepting
        && task["review_state"] == "changes_requested"
        && task["previous_run_id"] == input.run_id
        && task["state"] == "pending"
        && task["route_state"] == "unassigned";
    let current_result = task["state"] == "completed" && task["run_id"] == input.run_id;
    let result = if withdrawing_rejection {
        &task["previous_result"]
    } else if current_result {
        &task["result"]
    } else {
        return Err(fault(409, "board_review_result_changed"));
    };
    Ok(ReviewPlan {
        accepting,
        withdrawing_rejection,
        result,
        decision: if accepting {
            "accepted"
        } else {
            "changes_requested"
        },
    })
}

pub fn cancellable(task: &Value) -> bool {
    matches!(
        task["state"].as_str(),
        Some("scheduled" | "staged" | "pending" | "running" | "waiting")
    )
}

pub fn routable(task: &Value) -> PResult<()> {
    if task["state"] != "pending" || task["route_state"] != "unassigned" {
        return Err(fault(409, "board_task_not_routable"));
    }
    Ok(())
}

pub fn default_route(task: &Value, available: bool) -> bool {
    available && task["parent_id"].is_null() && task["result"].is_null()
}
