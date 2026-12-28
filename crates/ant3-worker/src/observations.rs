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
    Contributions(crate::host::ContributionPlan),
}

fn parse(store: &Host, text: &str, capacity: usize) -> Option<Plan> {
    if serde_json::from_str::<Vec<String>>(text).is_ok_and(|items| items.is_empty()) {
        return Some(Plan::Solo);
    }
    if let Some(keys) = fields(text) {
        return Some(Plan::Observations(keys));
    }
    store.plan_contributions(text, capacity).map(Plan::Contributions)
}

pub(super) async fn plan(
    store: &Host,
    model: &dyn Model,
    request: &str,
    capacity: usize,
    cancel: &CancellationToken,
) -> Plan {
    plan_with_timeout(store, model, request, capacity, cancel, Duration::from_secs(25)).await
}

async fn plan_with_timeout(
    store: &Host,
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
    parse(store, &reply.text, capacity).unwrap_or(Plan::Fallback("invalid_plan"))
}
