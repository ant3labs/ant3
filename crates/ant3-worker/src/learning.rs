//! One bounded, tool-free internal call on the executing provider. No delegated sessions.
use super::*;
use ant3_plugin_api::learning::Evidence;

pub(super) struct Job {
    pub provider: std::sync::Arc<ant3_models::Provider>,
    pub request: String,
    pub report: Report,
}

impl Job {
    pub(super) async fn run(self, store: Host, run: String, cancel: CancellationToken) {
        let memory_enabled = store
            .plugin_states()
            .map(|states| states.get("ant3-memory").copied().unwrap_or(true))
            .unwrap_or(true);
        if !memory_enabled {
            let _ = store.record(
                "memory.extracted",
                &run,
                json!({"skipped":"plugin_disabled"}),
            );
            return;
        }
        let result =
            match ant3_plugin_host::HostedModel::new(ant3_models::plugin(self.provider), &run) {
                Ok(model) => {
                    extract(&store, &model, &run, &self.request, &self.report, cancel).await
                }
                Err(error) => Err(fault(500, &error)),
            };
        let summary = match result {
            Ok(saved) => json!({"saved":saved}),
            Err(error) => json!({"error":error.1}),
        };
        let _ = store.record("memory.extracted", &run, summary);
    }
}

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

async fn extract(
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
    let attempt = uuid::Uuid::new_v4().to_string();
    let result = tokio::select! {
        biased;
        _=cancel.cancelled()=>Err(Error::new("cancelled")),
        result=tokio::time::timeout(Duration::from_secs(8),model.complete(input,&live,cancel.clone()))=>result
            .unwrap_or_else(|_| Err(Error::new("memory_timeout"))),
    };
    let admission = live.take_admission();
    super::runner::record_model_attempt(
        store,
        run,
        &attempt,
        &model.metadata(),
        &live,
        admission,
        &result,
    );
    let reply = result.map_err(|error| fault(502, &error.code))?;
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
