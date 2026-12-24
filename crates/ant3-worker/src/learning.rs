//! One bounded, tool-free internal call on the executing provider. No delegated sessions.
use super::*;
use ant3_plugin_api::learning::Evidence;

fn safe(value: &str, limit: usize) -> bool {
    ant3_plugin_api::security::safe_memory_text(value, limit)
}

fn collect_evidence(requests: Vec<String>, report: &Report) -> Evidence {
    let mut receipts = Vec::new();
    for (index, observation) in report.observations.iter().enumerate().rev() {
        let tool = observation.call.name.as_str();
        let output = &observation.output.content;
        if !matches!(
            tool,
            "file.read"
                | "file.find"
                | "file.grep"
                | "shell.run"
                | "shell.start"
                | "shell.session"
                | "web.read"
                | "web.search"
                | "browser"
        ) || output["running"] == true
        {
            continue;
        }
        let error = output["error"].as_str();
        if matches!(
            error,
            Some("cancelled" | "superseded_by_user_input" | "approval_denied")
        ) {
            continue;
        }
        let exit = output["exit_code"].as_i64();
        let failed =
            error.is_some() || exit.is_some_and(|value| value != 0) || output["success"] == false;
        if !failed && matches!(tool, "web.read" | "web.search" | "browser") {
            continue;
        }
        if !failed
            && matches!(tool, "shell.run" | "shell.start" | "shell.session")
            && exit != Some(0)
        {
            continue;
        }
        let mut entry = json!({"index": index, "tool": tool, "failed": failed, "exit": exit, "error": error.filter(|value| safe(value, 80))});
        for field in ["workdir", "command"] {
            if let Some(value) = observation.call.arguments[field]
                .as_str()
                .filter(|value| safe(value, 180))
            {
                entry[field] = json!(value);
            }
        }
        receipts.push(entry);
        if receipts.len() == 12 {
            break;
        }
    }
    receipts.reverse();
    Evidence {
        requests,
        receipts,
        successful: report.error.is_none(),
    }
}

pub(super) async fn extract(
    store: &Host,
    model: &dyn Model,
    run: &str,
    request: &str,
    report: &Report,
    cancel: CancellationToken,
) -> PResult<usize> {
    let requests = store.learning_requests(run, request)?;
    let keys = store
        .recall_private(&requests.join("\n"))?
        .into_iter()
        .map(|m| m["name"].clone())
        .collect::<Vec<_>>();
    let evidence = collect_evidence(requests, report);
    let input = ModelInput {
        system: super::prompts::MEMORY_EXTRACT.text.into(),
        text: json!({"requests":evidence.requests,"receipts":evidence.receipts,"prior_labels":keys,
            "success":evidence.successful})
        .to_string(),
        tools: Vec::new(),
        turns: Vec::new(),
    };
    let guard = cancel.clone().drop_guard();
    let live = LiveOutput::internal()
        .with_max_output_tokens(640)
        .with_purpose(ant3_plugin_api::model::ModelPurpose::Learning);
    let reply = tokio::select! {
        biased;
        _=cancel.cancelled()=>return Ok(0),
        result=tokio::time::timeout(Duration::from_secs(8),model.complete(input,&live,cancel.clone()))=>result
            .map_err(|_|fault(408,"memory_timeout"))?
            .map_err(|_|fault(502,"memory_model_failed"))?,
    };
    if !reply.calls.is_empty() || cancel.is_cancelled() {
        return Ok(0);
    }
    drop(guard);
    let body = reply.text.trim();
    let body = body
        .strip_prefix("```json")
        .and_then(|s| s.strip_suffix("```"))
        .unwrap_or(body);
    let candidates: Vec<Value> =
        serde_json::from_str(body).map_err(|_| fault(422, "memory_invalid_reply"))?;
    store.learn_private(run, now(), &evidence, &candidates)
}
