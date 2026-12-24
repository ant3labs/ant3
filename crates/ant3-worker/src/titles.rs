use crate::Host;
use ant3::{CancellationToken, LiveOutput, Model, ModelInput};
use ant3_models::Models;
use ant3_storage::error::PResult;
use serde_json::json;
use std::time::Duration;

pub async fn generate_board_titles(store: Host, models: Models, shutdown: CancellationToken) {
    while !shutdown.is_cancelled() {
        let result = tokio::select! {
            biased;
            _ = shutdown.cancelled() => break,
            result = update_next_title(&store, &models) => result,
        };
        match result {
            Ok(true) => continue,
            Ok(false) => {}
            Err(error) => eprintln!("Task title update failed: {error}"),
        }
        tokio::select! {
            _ = shutdown.cancelled() => break,
            _ = tokio::time::sleep(Duration::from_millis(300)) => {}
        }
    }
}

async fn update_next_title(store: &Host, models: &Models) -> PResult<bool> {
    if !store.core_enabled()? {
        return Ok(false);
    }
    let Some(job) = store.next_board_title()? else {
        return Ok(false);
    };
    let model = store.configured_models(models).1.default_provider();
    let request = job.request.clone();
    let request = &request
        [..request.floor_char_boundary(crate::orchestration::limits::TITLE_GENERATION_INPUT_BYTES)];
    let generated = match model {
        Some(model) => {
            let hosted = ant3_plugin_host::HostedModel::new_for(
                ant3_models::plugin(model),
                &job.task,
                ant3_plugin_host::ModelCall {
                    purpose: ant3_plugin_api::model::ModelPurpose::Title,
                    ..Default::default()
                },
            )
            .map_err(|error| ant3_storage::error::fault(500, &error))?;
            generate(store, &job.task, &hosted, request, &job.attachments).await
        }
        None => None,
    };
    store.finish_board_title(job, generated.as_deref())?;
    Ok(true)
}

async fn generate(
    store: &Host,
    task: &str,
    model: &dyn Model,
    request: &str,
    attachments: &[String],
) -> Option<String> {
    let input = ModelInput {
        system: super::prompts::TITLE.text.into(),
        text: json!({
            "request": request,
            "attachments": attachments,
        })
        .to_string(),
        tools: Vec::new(),
        turns: Vec::new(),
    };
    let cancel = CancellationToken::new();
    let _cancel_on_drop = cancel.clone().drop_guard();
    let output = LiveOutput::internal()
        .with_max_output_tokens(256)
        .with_purpose(ant3_plugin_api::model::ModelPurpose::Title);
    let result = tokio::time::timeout(
        Duration::from_secs(3),
        model.complete(input, &output, cancel.clone()),
    )
    .await
    .unwrap_or_else(|_| Err(ant3::Error::new("title_model_timeout")));
    if let Some(attempt) = output.attempt_record(
        &uuid::Uuid::new_v4().to_string(),
        &model.metadata(),
        output.take_admission(),
        &result,
    ) {
        let _ = store.record("execution.model_attempt", task, attempt);
    }
    result
        .ok()
        .filter(|reply| reply.calls.is_empty())
        .map(|reply| reply.text)
}
