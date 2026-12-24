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
            "Advance the shared goal. Owner checks coverage against the original request and patches unresolved areas via assess. Build on peer changes as they arrive. Work only on uncovered parts. On convergence stop expanding, publish remaining evidence and finish safely. Report failed or missing coverage honestly."
        }
        "integrate" => {
            "Integrate the contributions and compare what they actually establish with the original request and acceptance criteria. Read missing supporting evidence with core.board.result. When important gaps can be checked independently, open distinct follow-up tasks with core.swarm.manage open_batch if available. Let those contributions settle before final delivery. Reuse established facts, report remaining limits, and avoid repeating the fixed split."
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
