//! Resolve the evidence boundary before the first tool choice. Planning has
//! no tools. Portable work may request an empty workspace, never a project path.
use super::*;

fn fields(text: &str) -> Option<Vec<String>> {
    let keys: Vec<String> = serde_json::from_str(text.trim()).ok()?;
    let sample = ant3_plugin_api::runtime::runtime_sample();
    let keys = keys.into_iter().collect::<std::collections::BTreeSet<_>>();
    if keys.is_empty() || keys.iter().any(|k| sample.get(k).is_none()) {
        return None;
    }
    Some(keys.into_iter().collect())
}

pub(super) enum Plan {
    Solo,
    Fallback(&'static str),
    Observations(Vec<String>),
    Contributions(
        crate::orchestration::board::SplitInput,
        Vec<(usize, Vec<String>)>,
    ),
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Briefs {
    context: String,
    tasks: Vec<Value>,
}

fn parse(text: &str, capacity: usize) -> Option<Plan> {
    if serde_json::from_str::<Vec<String>>(text).is_ok_and(|items| items.is_empty()) {
        return Some(Plan::Solo);
    }
    if let Some(keys) = fields(text) {
        return Some(Plan::Observations(keys));
    }
    let mut requirements = Vec::new();
    let input = if let Ok(briefs) = serde_json::from_str::<Briefs>(text) {
        if briefs.context.len() > crate::orchestration::limits::TASK_INSTRUCTIONS_BYTES {
            return None;
        }
        let mut tasks = Vec::new();
        for (index, mut task) in briefs.tasks.into_iter().enumerate() {
            if let Some(raw) = task.as_object_mut()?.remove("required_tools") {
                let required = serde_json::from_value::<Vec<String>>(raw).ok()?;
                if !crate::orchestration::protocol::board::portable_tools(&required) {
                    return None;
                }
                if !required.is_empty() {
                    requirements.push((index, required));
                }
            }
            tasks.push(
                serde_json::from_value::<crate::orchestration::board::PublishInput>(task).ok()?,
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
        crate::orchestration::board::SplitInput {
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
    Some(Plan::Contributions(input, requirements))
}

pub(super) async fn plan(
    model: &dyn Model,
    request: &str,
    capacity: usize,
    cancel: &CancellationToken,
) -> Plan {
    plan_with_timeout(model, request, capacity, cancel, Duration::from_secs(25)).await
}

async fn plan_with_timeout(
    model: &dyn Model,
    request: &str,
    capacity: usize,
    cancel: &CancellationToken,
    timeout: Duration,
) -> Plan {
    let input = ModelInput {
        system: super::prompts::PLAN.text.into(),
        text: json!({"request":request,"capacity":capacity.min(4)}).to_string(),
        tools: vec![],
        turns: vec![],
    };
    let child = cancel.child_token();
    let _guard = child.clone().drop_guard();
    let live = LiveOutput::internal().with_max_output_tokens(1200);
    let reply = tokio::select! {
        _ = cancel.cancelled() => return Plan::Fallback("cancelled"),
        result = tokio::time::timeout(timeout, model.complete(input, &live, child)) => match result {
            Ok(Ok(reply)) => reply,
            Ok(Err(_)) => return Plan::Fallback("model_error"),
            Err(_) => return Plan::Fallback("timeout"),
        },
    };
    if !reply.calls.is_empty() {
        return Plan::Fallback("unexpected_tool");
    }
    parse(&reply.text, capacity).unwrap_or(Plan::Fallback("invalid_plan"))
}
