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
        Ok(Some(saved)) => json!({"saved": saved}),
        Ok(None) => json!({"skipped": "not_applicable"}),
        Err(error) => json!({"error": error.1}),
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
) -> PResult<Option<usize>> {
    let Some(prepared) = store.prepare_memory_learning(run, request, report)? else {
        return Ok(None);
    };
    let input = ModelInput {
        system: prepared.system_prompt,
        text: prepared.input_json,
        tools: Vec::new(),
        turns: Vec::new(),
    };
    let guard = cancel.clone().drop_guard();
    let live = LiveOutput::internal()
        .with_max_output_tokens(640)
        .with_purpose(ant3_plugin_api::model::ModelPurpose::Learning);
    let attempt = uuid::Uuid::new_v4().to_string();
    let result = super::runner::background_completion(model, input, &live, &cancel).await;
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
        return Ok(Some(0));
    }
    drop(guard);
    let body = reply.text.trim();
    let body = body
        .strip_prefix("```json")
        .and_then(|s| s.strip_suffix("```"))
        .unwrap_or(body);
    let candidates: Vec<Value> =
        serde_json::from_str(body).map_err(|_| fault(422, "memory_invalid_reply"))?;
    store
        .learn_private(run, now(), &prepared.evidence, &candidates)
        .map(Some)
}
