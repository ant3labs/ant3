//! One bounded, tool-free internal call on the executing provider. No delegated sessions.
use super::*;
use crate::host::LearningJob;

pub async fn run(store: Host, job: LearningJob, cancel: CancellationToken) {
    if !store
        .contribution_active("action", "memory.learn")
        .unwrap_or(false)
    {
        let _ = store.record(
            "memory.extracted",
            &job.run,
            json!({"skipped":"plugin_disabled"}),
        );
        return;
    }
    let result =
        match ant3_plugin_host::HostedModel::new(ant3_models::plugin(job.provider), &job.run) {
            Ok(model) => {
                extract(
                    &store,
                    &model,
                    &job.run,
                    &job.request,
                    &job.report,
                    cancel,
                )
                .await
            }
            Err(error) => Err(fault(500, &error)),
        };
    let summary = match result {
        Ok(saved) => json!({"saved":saved}),
        Err(error) => json!({"error":error.1}),
    };
    let _ = store.record("memory.extracted", &job.run, summary);
}

async fn extract(
    store: &Host,
    model: &dyn Model,
    run: &str,
    request: &str,
    report: &Value,
    cancel: CancellationToken,
) -> PResult<usize> {
    let requests = store.learning_requests(run, request)?;
    if requests.is_empty() {
        return Ok(0);
    }
    let keys = store
        .recall_private(&requests.join("\n"))?
        .into_iter()
        .map(|m| m["name"].clone())
        .collect::<Vec<_>>();
    let evidence = ant3_memory::collect_evidence(requests, report);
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
