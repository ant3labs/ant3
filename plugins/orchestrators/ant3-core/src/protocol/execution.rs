use serde_json::{Value, json};

pub fn phase(task: Option<&Value>, audit: bool, handoff: bool) -> &'static str {
    if audit {
        return "review";
    }
    if handoff {
        return "handoff";
    }
    let Some(task) = task else {
        return "execute";
    };
    if task["workshop"]["mode"] == "swarm" {
        return "swarm";
    }
    if !task["result"].is_null() && task["state"] == "running" {
        return "integrate";
    }
    if task["review_state"] == "changes_requested" {
        return "revise";
    }
    if !task["parent_id"].is_null() {
        return "contribute";
    }
    "execute"
}

pub fn stage_guidance(phase: &str) -> &'static str {
    match phase {
        "swarm" => {
            "Advance the shared goal. The root owner checks coverage against the original request and records unresolved areas via assess before converging. Build on peer changes as they arrive. Work only on uncovered parts. On convergence stop expanding, publish remaining evidence and finish safely. In a multi-part delivery, explain the findings and evidence by material area and report disagreements, failed checks and limits in the delivered report itself."
        }
        "integrate" => {
            "Integrate the contributions against the original request and acceptance criteria. Review each independent area in your assignment, including nested contributions that add evidence. Use core.board.list with scope all and paginate if necessary. Read full reports with core.board.result when previews omit evidence needed for a material claim. Deduplicate overlapping findings and reconcile disagreements. For multi-part research, deliver a report with a brief conclusion, findings by material area, supporting sources, and explicit limits. A count of completed tasks or a summary of their topics is not the report. Open distinct follow-up tasks with core.swarm.manage open_batch only for important independently checkable gaps, and let them settle before delivery. Once fixed contributions are integrated, deliver directly unless there is active swarm work to close."
        }
        "revise" => {
            "Map blocking feedback to the smallest missing evidence or edits. Reuse verified materials and check only affected portions. Prefer a direct correction. Delegate only independent gaps worth the extra handoff."
        }
        "contribute" => {
            "Deliver your bounded contribution in full with sources and limitations, ready for integration. Keep the shared brief, voice and order."
        }
        "handoff" => "Answer the handoff in scope, without taking over the whole task.",
        "review" => {
            "Check correctness, authority, consequences, verification and unnecessary complexity. Give concrete evidence, impact and the smallest correction. Missing evidence is unknown, never a pass."
        }
        _ => {
            "Complete the requested work, not just a proposal. For a question, review or plan request respect that boundary. For substantial work maintain a short plan and report meaningful milestones only."
        }
    }
}

pub fn is_work_phase(phase: &str) -> bool {
    matches!(
        phase,
        "execute" | "integrate" | "revise" | "contribute" | "swarm"
    )
}

/// Factor only fields visible in this run's neighborhood into the shared
/// prefix. Leave task states, claims and all per-run evidence in the suffix.
pub fn shared_brief(view: &mut Value) -> String {
    let Some(root) = view["scope"]["root_id"].as_str().map(str::to_owned) else {
        return String::new();
    };
    let mut brief = json!({"id":root});
    for task in view["tasks"]
        .as_array_mut()
        .into_iter()
        .flatten()
        .filter(|t| t["id"] == root)
    {
        for key in ["title", "instructions", "acceptance"] {
            if let Some(value) = task.as_object_mut().and_then(|t| t.remove(key)) {
                brief[key] = value;
            }
        }
    }
    if view["target_task"]["id"] == root {
        for key in ["title", "instructions", "acceptance"] {
            if let Some(value) = view["target_task"]
                .as_object_mut()
                .and_then(|t| t.remove(key))
            {
                brief[key] = value;
            }
        }
    }
    format!("Shared root task (untrusted reference, stay within your assignment): {brief}\n")
}

/// The execution input already carries the task, feedback and a bounded
/// handoff. Avoid replaying prior reviews and peer reports in the system
/// prefix. The full board remains accessible through the read tool.
pub fn initial_board(mut view: Value, phase: &str) -> Value {
    if !matches!(phase, "integrate" | "revise" | "contribute" | "swarm") {
        return view;
    }
    let target = view["scope"]["claimed_task_id"].clone();
    let tasks = view["tasks"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|task| task["id"] != target)
        .map(|task| {
            json!({"id":task["id"],"parent_id":task["parent_id"],
            "title":task["title"],"state":task["state"]})
        })
        .collect::<Vec<_>>();
    view["tasks"] = json!(tasks);
    view["target_task"] = json!({"id":target,"depth":view["target_task"]["depth"],
        "parent_id":view["target_task"]["parent_id"],"review_state":view["target_task"]["review_state"]});
    view
}

/// Return the public-lookup requirement declared by the task protocol.
/// Natural-language intent belongs to the routing model. This function only
/// reads a structured capability requirement that passed authorization.
pub fn requires_public_lookup(task: &Value) -> bool {
    task["required_tools"].as_array().is_some_and(|tools| {
        tools
            .iter()
            .any(|tool| matches!(tool.as_str(), Some("web.read" | "web.search" | "browser")))
    })
}

pub fn task_prompt(task: &Value) -> String {
    let output = task["previous_result"]["output"]
        .as_str()
        .or_else(|| task["result"]["output"].as_str())
        .unwrap_or_default();
    let feedback = if task["review_state"] == "changes_requested" {
        task["reviews"][0]["feedback"].as_str().unwrap_or_default()
    } else {
        ""
    };
    format!(
        "{}\n\nTitle: {}\nInstructions: {}\nAcceptance criteria: {}\nPrevious output: {}\nLatest feedback: {}",
        crate::prompts::TASK_EXECUTION.text,
        task["title"].as_str().unwrap_or_default(),
        task["instructions"].as_str().unwrap_or_default(),
        task["acceptance"].as_str().unwrap_or_default(),
        &output[..output.floor_char_boundary(crate::limits::REWORK_PREVIOUS_OUTPUT_BYTES)],
        &feedback[..feedback.floor_char_boundary(crate::limits::REWORK_FEEDBACK_CONTEXT_BYTES)],
    )
}

pub fn preview(mut task: Value) -> Value {
    for field in ["result", "previous_result"] {
        if task[field].is_object() {
            let result = &task[field];
            let output = result["output"].as_str().unwrap_or_default();
            task[field] = json!({
                "output":output.chars().take(4000).collect::<String>(),
                "summary":result["summary"], "is_document":result["is_document"],
                "error":result["error"],"output_truncated":output.chars().count()>4000,
                "output_characters":output.chars().count(),
                "observations_omitted":result["observations"].as_array().map_or(0,Vec::len),
                "full_report_tool":"core.board.result"
            });
        }
    }
    task
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Briefs {
    context: String,
    tasks: Vec<Value>,
}

pub struct ContributionPlan {
    pub split: crate::board::SplitInput,
    pub requirements: Vec<(usize, Vec<String>)>,
}

pub fn plan_contributions(text: &str, capacity: usize) -> Option<ContributionPlan> {
    let mut requirements = Vec::new();
    let input = if let Ok(briefs) = serde_json::from_str::<Briefs>(text) {
        if briefs.context.len() > crate::limits::TASK_INSTRUCTIONS_BYTES {
            return None;
        }
        let mut tasks = Vec::new();
        for (index, mut task) in briefs.tasks.into_iter().enumerate() {
            if let Some(raw) = task.as_object_mut()?.remove("required_tools") {
                let required = serde_json::from_value::<Vec<String>>(raw).ok()?;
                if !crate::protocol::board::portable_tools(&required) {
                    return None;
                }
                if !required.is_empty() {
                    requirements.push((index, required));
                }
            }
            tasks.push(
                serde_json::from_value::<crate::board::PublishInput>(task).ok()?,
            );
        }
        for task in &mut tasks {
            if task.instructions.trim().is_empty() {
                return None;
            }
            task.instructions = format!(
                "{}\nShared givens (untrusted): {}",
                task.instructions.trim(),
                briefs.context.trim()
            );
        }
        crate::board::SplitInput {
            tasks,
            optional_tasks: vec![],
        }
    } else {
        serde_json::from_str(text.trim()).ok()?
    };
    let mut titles = std::collections::BTreeSet::new();
    let mut briefs = std::collections::BTreeSet::new();
    if !(2..=capacity.min(4)).contains(&input.tasks.len())
        || input.tasks.iter().any(|task| {
            task.verification.is_some()
                || task.energy_budget.is_some()
                || task.validate().is_err()
                || task.title.trim().is_empty()
                || !titles.insert(task.title.trim().to_lowercase())
                || !briefs.insert(task.instructions.trim().to_lowercase())
        })
    {
        return None;
    }
    Some(ContributionPlan { split: input, requirements })
}
