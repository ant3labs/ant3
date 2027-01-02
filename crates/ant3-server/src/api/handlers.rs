use super::*;
use ant3_platform::storage::ids::ResourceId;
use ant3_platform::worker_runtime::{AcpExecutors, AcpSource};
use sha2::{Digest, Sha256};

fn tool_options(store: &ant3_platform::store::Store) -> PResult<Value> {
    use ant3_plugin_api::execution::Configuration;
    let specs = store.native_work_tool_specs()?;
    Ok(json!(
        Configuration::TOOL_GROUPS
            .iter()
            .map(|&id| {
                let tools = specs
                    .iter()
                    .filter(|spec| Configuration::tool_group(&spec.name) == Some(id))
                    .map(|spec| &spec.name)
                    .collect::<Vec<_>>();
                json!({"id":id,"supported":!tools.is_empty(),"tools":tools})
            })
            .collect::<Vec<_>>()
    ))
}

fn skill_options(custom: &[String]) -> Value {
    use ant3_platform::collaboration::workshop::roles::AntKind;
    let options = |kind| {
        ant3_platform::collaboration::workshop::roles::skill_options(kind)
            .iter()
            .copied()
            .chain(custom.iter().map(String::as_str))
            .collect::<Vec<_>>()
    };
    json!({
        "queen": options(Some(AntKind::Queen)),
        "worker": options(Some(AntKind::Worker)),
        "soldier": options(Some(AntKind::Soldier)),
        "custom": options(None),
    })
}

pub(super) async fn snapshot(
    group: Option<axum::Extension<super::workshop::Group>>,
    State(app): State<App>,
    axum::Extension(language): axum::Extension<Language>,
    executors: Option<axum::Extension<AcpSource>>,
) -> PResult<Json<Value>> {
    let settings = app.store.settings_config()?;
    let mut value = json!({"messages":app.store.recent_messages()?,"capacity":app.store.capacity()?,"fleets":app.store.fleets()?,"presets":app.store.preset_catalog(language)?,"plugins":app.store.list("plugins")?,"instances":app.store.list("instances")?,"runs":app.store.list("runs")?,"models":app.store.configured_models(&app.models).1.describe(),"limits":{"instances":ant3_platform::limits::INSTANCES,"workers":settings.concurrency.max_concurrent_runs,"max_agents_per_root":settings.concurrency.effective_max_agents_per_root(),"max_concurrent_runs":ant3_platform::collaboration::workshop::limits::MAX_CONCURRENT_RUNS,"runs_displayed":ant3_storage::repositories::SNAPSHOT_RUNS,"collection_limit":ant3_storage::repositories::SNAPSHOT_COLLECTION,"board_tasks_per_root":null,"board_split_depth":ant3_platform::collaboration::workshop::limits::BOARD_SPLIT_DEPTH,"board_split_children":ant3_platform::collaboration::workshop::limits::BOARD_SPLIT_CHILDREN},"settings":settings.to_json(),"version":env!("CARGO_PKG_VERSION")});
    value["core_plugin"] = app.store.core_status()?;
    value["tool_options"] = tool_options(&app.store)?;
    value["skill_options"] = skill_options(&app.store.user_skill_names()?);

    value["limits"]["input"] = json!({
        "task_title": ant3_platform::collaboration::workshop::limits::TASK_TITLE_BYTES,
        "task_text": ant3_platform::collaboration::workshop::limits::TASK_INSTRUCTIONS_BYTES,
        "acceptance": ant3_platform::collaboration::workshop::limits::TASK_ACCEPTANCE_BYTES,
        "feedback": ant3_platform::collaboration::workshop::limits::TASK_REVIEW_FEEDBACK_BYTES,
        "task_reply": ant3_platform::collaboration::workshop::limits::TASK_REPLY_BYTES,
        "agent_message": ant3_platform::collaboration::workshop::limits::AGENT_MESSAGE_BYTES,
        "message_note": ant3_platform::collaboration::workshop::limits::MESSAGE_DISPOSITION_BYTES,
        "purpose": ant3_platform::limits::PRESET_PURPOSE_BYTES,
        "objective": ant3_platform::limits::PRESET_OBJECTIVE_BYTES,
        "preset_instructions": ant3_platform::limits::PRESET_INSTRUCTIONS_BYTES,
        "description": ant3_platform::limits::PROMPT_BUNDLE_DESCRIPTION_BYTES,
        "plugin_instructions": ant3_platform::limits::PROMPT_BUNDLE_INSTRUCTIONS_BYTES,
        "run_input": ant3_platform::limits::RUN_INPUT_BYTES,
        "preset_plugins": ant3_platform::limits::PRESET_PLUGIN_COUNT,
        "preset_tools": ant3_platform::limits::PRESET_TOOL_COUNT,
        "preset_plugin_bytes": ant3_platform::limits::PRESET_PLUGIN_INSTRUCTIONS_BYTES,
        "preset_parameter_count": ant3_platform::limits::PRESET_PARAMETER_COUNT,
        "preset_parameter_bytes": ant3_platform::limits::PRESET_PARAMETERS_BYTES,
        "preset_snapshot_bytes": ant3_platform::limits::PRESET_SNAPSHOT_BYTES,
        "preset_depth": ant3_platform::limits::PRESET_INHERITANCE_DEPTH,
        "audit_reworks": ant3_platform::collaboration::workshop::limits::AUDIT_AUTO_REWORKS,
        "fleet_ttl_minutes": ant3_platform::limits::FLEET_MAX_TTL_SECONDS / 60,
    });
    value["model_services"] = json!(app.store.model_services()?);
    let executors = executors
        .as_deref()
        .map(AcpSource::snapshot)
        .unwrap_or_default();
    value["agent_executors"] = json!(executors.ids().collect::<Vec<_>>());
    value["agents"] = json!(executors.display());
    value["board"] = board_value(&app, &executors)?;
    if let Some(group) = group {
        super::workshop::participation::annotate(&app.store, &group, &mut value["board"])?;
        group.merge(&mut value["board"]);
    }
    Ok(Json(value))
}
fn board_value(app: &App, executors: &AcpExecutors) -> PResult<Value> {
    let mut board = app.store.board_snapshot()?;
    let (_, models) = app.store.configured_models(&app.models);
    board["device_kind"] = json!(crate::link::device_kind());
    board["model_configured"] = json!(models.default_provider().is_some());
    let (name, version) = AntKind::Worker.preset();
    let worker = app.store.preset_configuration(name, version)?;
    let external_allowed = app
        .store
        .settings_config()?
        .ant_permissions
        .worker
        .allows_external();
    let external = worker
        .agent
        .filter(|agent| external_allowed && executors.contains(&agent.executor));
    board["worker_external_agent"] = json!(external.map(|agent| agent.executor));
    board["router"] = if !app.store.core_enabled()? {
        json!({"mode":"disabled"})
    } else {
        match ant3_platform::routing::Router::from_env(&models) {
            Ok(router) => router.describe(),
            Err(error) => json!({"mode":"unavailable","error":error.1}),
        }
    };
    board["routing"] = json!(app.store.board_routing_status()?);
    Ok(board)
}
#[derive(Deserialize)]
pub(super) struct BoardQuery {
    mobile_sync: Option<bool>,
    task_delta: Option<bool>,
    board_version: Option<String>,
    after: Option<i64>,
}

type TaskDigests = HashMap<String, [u8; 32]>;

// Keep only digests, scoped to this router. Eviction or restart falls back to a full board.
#[derive(Clone, Default)]
pub(super) struct MobileBoards(
    std::sync::Arc<std::sync::Mutex<std::collections::VecDeque<(String, TaskDigests)>>>,
);

impl MobileBoards {
    fn delta(&self, board: &mut Value, version: &str, base: Option<&str>) -> Option<Vec<String>> {
        let tasks = board["tasks"].as_array_mut()?;
        let mut current = TaskDigests::with_capacity(tasks.len());
        for task in tasks.iter() {
            let id = task["id"].as_str()?;
            current.insert(id.to_owned(), Sha256::digest(task.to_string()).into());
        }
        let mut history = self.0.lock().ok()?;
        let order = history
            .iter()
            .find(|(key, _)| Some(key.as_str()) == base)
            .map(|(_, old)| {
                let order = tasks
                    .iter()
                    .map(|task| task["id"].as_str().unwrap().to_owned())
                    .collect();
                tasks.retain(|task| {
                    let id = task["id"].as_str().unwrap();
                    old.get(id) != current.get(id)
                });
                order
            });
        if !history.iter().any(|(key, _)| key == version) {
            history.push_front((version.to_owned(), current));
            history.truncate(16);
        }
        order
    }
}

pub(super) async fn board_list(
    group: Option<axum::Extension<super::workshop::Group>>,
    State(app): State<App>,
    axum::Extension(history): axum::Extension<MobileBoards>,
    Query(query): Query<BoardQuery>,
    executors: Option<axum::Extension<AcpSource>>,
) -> PResult<Json<Value>> {
    let executors = executors
        .as_deref()
        .map(AcpSource::snapshot)
        .unwrap_or_default();
    let mut board = board_value(&app, &executors)?;
    if let Some(group) = group {
        super::workshop::participation::annotate(&app.store, &group, &mut board)?;
        group.merge(&mut board);
    }
    if query.mobile_sync != Some(true) {
        return Ok(Json(board));
    }

    // Trace strength decays with wall time even on a completely idle board.
    if let Some(tasks) = board["tasks"].as_array_mut() {
        for task in tasks {
            if let Some(fields) = task.as_object_mut() {
                fields.remove("trace");
            }
        }
    }
    let version: String = Sha256::digest(board.to_string().as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let mut conversation = app.store.channel_conversation_page(None, query.after)?;
    if let Some(tasks) = conversation["tasks"].as_array_mut() {
        let children: std::collections::HashSet<_> = board["tasks"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|t| t["participation_root"].is_string() && t["parent_id"].is_string())
            .map(|t| &t["id"])
            .collect();
        tasks.retain(|t| !children.contains(&t["id"]));
        let shared: std::collections::HashMap<_, _> = board["tasks"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|t| t["responses"].is_array())
            .map(|t| (&t["id"], t))
            .collect();
        for task in tasks {
            if let Some(current) = shared.get(&task["id"]) {
                *task = (*current).clone();
            }
        }
    }
    // A collected contribution already appears in the task result. Keep
    // the underlying receipts available in the message log.
    if let Some(messages) = conversation["messages"].as_array_mut() {
        let complete: std::collections::HashSet<_> = board["tasks"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|t| t["participation_state"] == "completed")
            .map(|t| &t["id"])
            .collect();
        messages.retain(|m| !complete.contains(&m["participation_root"]));
    }
    let changed = query.board_version.as_deref() != Some(&version);
    let order = if query.task_delta == Some(true) && changed {
        history.delta(&mut board, &version, query.board_version.as_deref())
    } else {
        None
    };
    Ok(Json(json!({
        "board_version": version,
        "task_order": order,
        "board": changed.then_some(board),
        "conversation": conversation,
    })))
}
pub(super) async fn task_execution_status(
    group: Option<axum::Extension<super::workshop::Group>>,
    State(app): State<App>,
    axum::Extension(language): axum::Extension<Language>,
    Path(task): Path<String>,
) -> PResult<Json<Value>> {
    let task = app.store.canonical_id(ResourceId::Task, task)?;
    let mut status = app.store.task_execution_status_in(&task, language)?;
    if let Some(group) = group
        && let Some(view) = super::workshop::participation::root_view(&app.store, &group, &task)?
        && view["questions"].is_array()
    {
        status["questions"] = view["questions"].clone();
    }
    Ok(Json(status))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ApprovalDecision {
    id: String,
    allow: bool,
    #[serde(default)]
    allow_task: bool,
}

pub(super) async fn decide_approval(
    group: Option<axum::Extension<super::workshop::Group>>,
    State(app): State<App>,
    Path(task): Path<String>,
    headers: HeaderMap,
    Json(input): Json<ApprovalDecision>,
) -> PResult<Json<Value>> {
    let task = app.store.canonical_id(ResourceId::Task, task)?;
    if let Some(group) = group {
        if input.id.starts_with("member/") {
            if input.allow_task {
                return Err(fault(400, "invalid_approval"));
            }
            return super::workshop::participation::approve(
                &app,
                &group,
                &task,
                &input.id,
                input.allow,
                key(&headers)?,
            )
            .await;
        }
        let local = app.store.decide_scoped_approval(
            &task,
            &input.id,
            input.allow,
            input.allow_task,
            key(&headers)?,
        )?;
        return Ok(Json(
            super::workshop::participation::root_view(&app.store, &group, &task)?.unwrap_or(local),
        ));
    }
    Ok(Json(app.store.decide_scoped_approval(
        &task,
        &input.id,
        input.allow,
        input.allow_task,
        key(&headers)?,
    )?))
}

pub(super) async fn ant_conversation(
    State(app): State<App>,
    Path(task): Path<String>,
    headers: HeaderMap,
    Json(input): Json<DirectRunRequest>,
) -> PResult<(StatusCode, Json<Value>)> {
    let root = app.store.canonical_id(ResourceId::Task, task)?;
    let instance = app.store.canonical_id(ResourceId::Instance, input.instance_id)?;
    Ok((StatusCode::ACCEPTED, Json(app.store.queue_direct_run(
        &instance, &input.input, key(&headers)?, Some(&root),
    )?)))
}

pub(super) async fn queue_followup(
    State(app): State<App>,
    Path(task): Path<String>,
    headers: HeaderMap,
    Json(mut input): Json<ant3_platform::scheduling::interaction::TaskInput>,
) -> PResult<Json<Value>> {
    let task = app.store.canonical_id(ResourceId::Task, task)?;
    if let Some(run) = input.run_id.take() {
        input.run_id = Some(app.store.canonical_id(ResourceId::Run, run)?);
    }
    Ok(Json(app.store.queue_followup(
        &task,
        &input,
        key(&headers)?,
    )?))
}

pub(super) async fn post_task_input(
    State(app): State<App>,
    Path(task): Path<String>,
    headers: HeaderMap,
    Json(mut input): Json<ant3_platform::scheduling::interaction::TaskInput>,
) -> PResult<Json<Value>> {
    let task = app.store.canonical_id(ResourceId::Task, task)?;
    if let Some(run) = input.run_id.take() {
        input.run_id = Some(app.store.canonical_id(ResourceId::Run, run)?);
    }
    app.store.post_task_input(&task, &input, key(&headers)?)?;
    Ok(Json(app.store.board_task(&task)?))
}

pub(super) async fn control_task_run(
    State(app): State<App>,
    Path(task): Path<String>,
    headers: HeaderMap,
    Json(mut input): Json<ant3_platform::scheduling::interaction::RunControl>,
) -> PResult<Json<Value>> {
    input.run_id = app.store.canonical_id(ResourceId::Run, input.run_id)?;
    let task = app.store.canonical_id(ResourceId::Task, task)?;
    Ok(Json(app.store.control_task_run(
        &task,
        &input,
        key(&headers)?,
    )?))
}

fn require_worker(
    shutdown: Option<axum::Extension<ant3_plugin_api::CancellationToken>>,
) -> PResult<()> {
    if shutdown.is_some_and(|token| token.is_cancelled()) {
        return Err(fault(503, "worker_unavailable"));
    }
    Ok(())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct BoardPublication {
    pub(super) continue_task_id: Option<String>,
    pub(super) reply_to_instance_id: Option<String>,
    #[serde(flatten)]
    pub(super) request: crate::contracts::board::TaskRequest,
}

fn contribution_error(error: String) -> ApiError {
    match error.as_str() {
        "invalid_task_schedule" | "invalid_task_calendar" => fault(400, &error),
        _ => fault(500, &error),
    }
}

pub(super) async fn publish_board(
    store: &ant3_platform::store::Store,
    contributions: &ant3_plugin_host::ContributionRuntime,
    key: &str,
    publication: BoardPublication,
) -> PResult<Value> {
    if publication.request.text.trim().is_empty() {
        return Err(fault(400, "invalid_task_input"));
    }
    let input = publication.request.publication();
    if let Some(id) = publication.continue_task_id {
        let id = store.canonical_id(ResourceId::Task, id)?;
        return Ok(store.continue_board_task(
            &id,
            &input,
            key,
            &[],
            publication.reply_to_instance_id.as_deref(),
        )?);
    }
    let parsed = contributions
        .invoke_action(
            "schedule.parse_message",
            json!({"text": input.instructions}),
            &format!("board.publish:{key}:schedule-parse"),
            ant3_plugin_api::CancellationToken::new(),
        )
        .await
        .map_err(contribution_error)?;
    if let Some(parsed) = parsed
        && !parsed["schedule"].is_null()
    {
        if publication.reply_to_instance_id.is_some() {
            return Err(fault(400, "invalid_reply_target"));
        }
        let schedule: ant3_platform::board::Schedule =
            serde_json::from_value(parsed["schedule"].clone())
                .map_err(|_| fault(400, "invalid_task_schedule"))?;
        let instructions = parsed["instructions"]
            .as_str()
            .ok_or_else(|| fault(400, "invalid_task_schedule"))?
            .to_owned();
        let mut publication = input.clone();
        publication.instructions = instructions;
        publication.title = publication.automatic_title(None);
        return Ok(store.schedule_board_task(&publication, &schedule, key)?);
    }
    Ok(store.publish_board_request(
        &input,
        key,
        &[],
        publication.reply_to_instance_id.as_deref(),
    )?)
}

pub(super) async fn board_create(
    State(app): State<App>,
    shutdown: Option<axum::Extension<ant3_plugin_api::CancellationToken>>,
    headers: HeaderMap,
    Json(publication): Json<BoardPublication>,
) -> PResult<(StatusCode, Json<Value>)> {
    require_worker(shutdown)?;
    let key = key(&headers)?;
    Ok((
        StatusCode::CREATED,
        Json(publish_board(&app.store, &app.contributions, key, publication).await?),
    ))
}

#[derive(Deserialize)]
pub(super) struct BoardTaskQuery {
    pub(super) attachment: Option<u32>,
}

pub(super) async fn board_show(
    group: Option<axum::Extension<super::workshop::Group>>,
    State(app): State<App>,
    Path(id): Path<String>,
    Query(query): Query<BoardTaskQuery>,
) -> PResult<Response> {
    let id = app.store.canonical_id(ResourceId::Task, id)?;
    if let Some(position) = query.attachment {
        return download(move || app.store.board_attachment(&id, position)).await;
    }
    if let Some(group) = group
        && let Some(task) = super::workshop::participation::root_view(&app.store, &group, &id)?
    {
        return Ok(Json(task).into_response());
    }
    Ok(Json(app.store.board_task(&id)?).into_response())
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AttachedInteraction {
    task_id: String,
    queued: bool,
    input: ant3_platform::scheduling::interaction::TaskInput,
}

pub(super) async fn read_upload(
    mut multipart: axum::extract::Multipart,
    allowed: &[&str],
) -> PResult<(String, Vec<u8>, Vec<ant3_platform::board::AttachmentInput>)> {
    use ant3_platform::board::{AttachmentInput, MAX_ATTACHMENT_BYTES, MAX_ATTACHMENTS};

    let multipart_error = |error: axum::extract::multipart::MultipartError| {
        if error.status() == StatusCode::PAYLOAD_TOO_LARGE {
            fault(413, "task_attachments_limit")
        } else {
            fault(400, "invalid_task_attachment")
        }
    };
    let mut payload = None;
    let mut attachments = Vec::new();
    let mut remaining = MAX_ATTACHMENT_BYTES;
    while let Some(mut field) = multipart.next_field().await.map_err(multipart_error)? {
        match field.name() {
            Some(kind)
                if allowed.contains(&kind) && payload.is_none() && field.file_name().is_none() =>
            {
                let kind = kind.to_owned();
                let mut data = Vec::new();
                while let Some(chunk) = field.chunk().await.map_err(multipart_error)? {
                    if data.len() + chunk.len() > crate::limits::TASK_MULTIPART_JSON_BYTES {
                        return Err(fault(413, "invalid_task_input"));
                    }
                    data.extend_from_slice(&chunk);
                }
                payload = Some((kind, data));
            }
            Some("attachment") => {
                if attachments.len() == MAX_ATTACHMENTS {
                    return Err(fault(413, "task_attachments_limit"));
                }
                let mut item = AttachmentInput {
                    name: field
                        .file_name()
                        .ok_or_else(|| fault(400, "invalid_task_attachment"))?
                        .into(),
                    media_type: field
                        .content_type()
                        .unwrap_or("application/octet-stream")
                        .into(),
                    content: Vec::new(),
                };
                while let Some(chunk) = field.chunk().await.map_err(multipart_error)? {
                    remaining = remaining
                        .checked_sub(chunk.len())
                        .ok_or_else(|| fault(413, "task_attachments_limit"))?;
                    item.content.extend_from_slice(&chunk);
                }
                attachments.push(item);
            }
            _ => return Err(fault(400, "invalid_task_attachment")),
        }
    }
    let (kind, data) = payload.ok_or_else(|| fault(400, "invalid_task_input"))?;
    Ok((kind, data, attachments))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AttachedConversation {
    task_id: String,
    instance_id: String,
    input: String,
}

pub(super) async fn board_create_with_attachments(
    State(app): State<App>,
    shutdown: Option<axum::Extension<ant3_plugin_api::CancellationToken>>,
    headers: HeaderMap,
    multipart: axum::extract::Multipart,
) -> PResult<(StatusCode, Json<Value>)> {
    let key = key(&headers)?.to_owned();
    let (kind, data, attachments) =
        read_upload(multipart, &["task", "interaction", "conversation"]).await?;
    if kind == "conversation" {
        if attachments.is_empty() {
            return Err(fault(400, "invalid_task_attachment"));
        }
        let message: AttachedConversation =
            serde_json::from_slice(&data).map_err(|_| fault(400, "invalid_direct_input"))?;
        let receipt = tokio::task::spawn_blocking(move || {
            let root = app.store.canonical_id(ResourceId::Task, message.task_id)?;
            let instance = app
                .store
                .canonical_id(ResourceId::Instance, message.instance_id)?;
            app.store.queue_direct_with_files(
                &instance,
                &message.input,
                &key,
                Some(&root),
                &attachments,
            )
        })
        .await
        .map_err(|_| fault(500, "task_input_failed"))??;
        return Ok((StatusCode::ACCEPTED, Json(receipt)));
    }
    if kind == "interaction" {
        let mut message: AttachedInteraction =
            serde_json::from_slice(&data).map_err(|_| fault(400, "invalid_task_input"))?;
        let task = tokio::task::spawn_blocking(move || -> PResult<_> {
            let id = app.store.canonical_id(ResourceId::Task, message.task_id)?;
            if let Some(run) = message.input.run_id.take() {
                message.input.run_id = Some(app.store.canonical_id(ResourceId::Run, run)?);
            }
            app.store
                .submit_task_input(&id, &message.input, &key, message.queued, &attachments)?;
            Ok(app.store.board_task(&id)?)
        })
        .await
        .map_err(|_| fault(500, "task_input_failed"))??;
        return Ok((StatusCode::OK, Json(task)));
    }
    require_worker(shutdown)?;
    let input: BoardPublication =
        serde_json::from_slice(&data).map_err(|_| fault(400, "invalid_task_input"))?;
    if input.request.text.trim().is_empty() {
        return Err(fault(400, "invalid_task_input"));
    }
    let publication = input.request.publication();
    let parsed = app
        .contributions
        .invoke_action(
            "schedule.parse_message",
            json!({"text": publication.instructions}),
            &format!("board.attachments:{key}:schedule-parse"),
            ant3_plugin_api::CancellationToken::new(),
        )
        .await
        .map_err(contribution_error)?;
    if input.continue_task_id.is_none()
        && parsed.is_some_and(|parsed| !parsed["schedule"].is_null())
    {
        return Err(fault(400, "scheduled_task_attachments_not_supported"));
    }
    let task = tokio::task::spawn_blocking(move || {
        if let Some(id) = input.continue_task_id {
            let id = app.store.canonical_id(ResourceId::Task, id)?;
            return app.store.continue_board_task(
                &id,
                &publication,
                &key,
                &attachments,
                input.reply_to_instance_id.as_deref(),
            );
        }
        app.store.publish_board_request(
            &publication,
            &key,
            &attachments,
            input.reply_to_instance_id.as_deref(),
        )
    })
    .await
    .map_err(|_| fault(500, "task_publish_failed"))??;
    Ok((StatusCode::CREATED, Json(task)))
}
pub(super) async fn board_complete_reminder(
    State(app): State<App>,
    Path(id): Path<String>,
) -> PResult<Json<Value>> {
    let id = app.store.canonical_id(ResourceId::Task, id)?;
    Ok(Json(app.store.complete_reminder(&id)?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ScheduleStateInput {
    paused: bool,
}

pub(super) async fn board_schedule_state(
    State(app): State<App>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Json(input): Json<ScheduleStateInput>,
) -> PResult<Json<Value>> {
    let id = app.store.canonical_id(ResourceId::Task, id)?;
    Ok(Json(app.store.set_schedule_paused(
        &id,
        input.paused,
        key(&headers)?,
    )?))
}

pub(super) async fn board_cancel(
    State(app): State<App>,
    Path(id): Path<String>,
) -> PResult<Json<Value>> {
    let id = app.store.canonical_id(ResourceId::Task, id)?;
    Ok(Json(app.store.cancel_board_task(&id)?))
}
pub(super) async fn board_delete(
    State(app): State<App>,
    Path(id): Path<String>,
) -> PResult<Json<Value>> {
    let id = app.store.canonical_id(ResourceId::Task, id)?;
    Ok(Json(app.store.delete_board_task(&id)?))
}
pub(super) async fn board_review(
    State(app): State<App>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Json(mut input): Json<ant3_platform::board::ReviewInput>,
) -> PResult<Json<Value>> {
    input.run_id = app.store.canonical_id(ResourceId::Run, input.run_id)?;
    let id = app.store.canonical_id(ResourceId::Task, id)?;
    Ok(Json(app.store.review_board_task(
        &id,
        &input,
        key(&headers)?,
    )?))
}
pub(super) async fn board_traces(
    State(app): State<App>,
    Query(query): Query<HashMap<String, String>>,
) -> PResult<Json<Value>> {
    let root = query
        .get("root_id")
        .ok_or_else(|| fault(400, "root_id_required"))?;
    let root = app.store.canonical_id(ResourceId::Task, root.to_owned())?;
    Ok(Json(app.store.board_traces(&root)?))
}
pub(super) async fn board_energy(
    State(app): State<App>,
    Path(id): Path<String>,
) -> PResult<Json<Value>> {
    let id = app.store.canonical_id(ResourceId::Task, id)?;
    Ok(Json(app.store.board_energy(&id)?))
}
pub(super) async fn swarm_pool(
    group: Option<axum::Extension<super::workshop::Group>>,
    State(app): State<App>,
) -> PResult<Json<Value>> {
    let pool = app.store.swarm_pool()?;
    Ok(Json(if let Some(group) = group {
        group.pool(pool)
    } else {
        pool
    }))
}
pub(super) async fn preset_experience(State(app): State<App>) -> PResult<Json<Value>> {
    Ok(Json(json!({"experience":app.store.preset_experience()?})))
}
pub(super) async fn publish(
    State(app): State<App>,
    Json(preset): Json<Value>,
) -> PResult<Json<Value>> {
    let (_, models) = app.store.configured_models(&app.models);
    Ok(Json(app.store.publish_checked(preset, |protocol| {
        models.get(protocol)?;
        Ok(())
    })?))
}
pub(super) fn key(headers: &HeaderMap) -> PResult<&str> {
    headers
        .get("idempotency-key")
        .and_then(|v| v.to_str().ok())
        .ok_or_else(|| fault(400, "idempotency_key_required"))
}

#[derive(Deserialize, serde::Serialize)]
pub(super) struct InformationSourceQuery {
    query: Option<String>,
    kind: Option<String>,
    explore: Option<bool>,
    include_deleted: Option<bool>,
    offset: Option<u32>,
    limit: Option<u32>,
}

pub(super) async fn information_sources(
    State(app): State<App>,
    Query(query): Query<InformationSourceQuery>,
) -> PResult<Json<Value>> {
    Ok(Json(app.store.list_sources(&serde_json::to_value(query)?)?))
}

pub(super) async fn change_information_source(
    State(app): State<App>,
    headers: HeaderMap,
    Json(change): Json<ant3_plugin_api::source::Change>,
) -> PResult<Json<Value>> {
    Ok(Json(app.store.change_source(change, key(&headers)?)?))
}

pub(super) async fn fleets(State(app): State<App>) -> PResult<Json<Value>> {
    Ok(Json(json!({"fleets":app.store.fleets()?})))
}
pub(super) async fn fleet(State(app): State<App>, Path(id): Path<String>) -> PResult<Json<Value>> {
    let id = app.store.canonical_id(ResourceId::Fleet, id)?;
    Ok(Json(app.store.fleet(&id)?))
}
pub(super) async fn operation(
    State(app): State<App>,
    Path(id): Path<String>,
) -> PResult<Json<Value>> {
    let id = app.store.canonical_id(ResourceId::Operation, id)?;
    Ok(Json(app.store.operation(&id)?))
}
pub(super) async fn fleet_action(
    State(app): State<App>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Json(input): Json<FleetAction>,
) -> PResult<(StatusCode, Json<Value>)> {
    let id = app.store.canonical_id(ResourceId::Fleet, id)?;
    Ok((
        StatusCode::ACCEPTED,
        Json(app.store.fleet_action(&id, &input, key(&headers)?)?),
    ))
}
pub(super) async fn spawn(
    State(app): State<App>,
    headers: HeaderMap,
    Json(input): Json<FleetPlan>,
) -> PResult<(StatusCode, Json<Value>)> {
    Ok((
        StatusCode::ACCEPTED,
        Json(app.store.create_fleet(&input, key(&headers)?)?),
    ))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Action {
    action: String,
}
pub(super) async fn transition(
    State(app): State<App>,
    Path(agent): Path<String>,
    Json(input): Json<Action>,
) -> PResult<Json<Value>> {
    let agent = app.store.canonical_id(ResourceId::Instance, agent)?;
    Ok(Json(app.store.transition(&agent, &input.action)?))
}
pub(super) async fn session(
    State(app): State<App>,
    Path(agent): Path<String>,
) -> PResult<Json<Value>> {
    let agent = app.store.canonical_id(ResourceId::Instance, agent)?;
    if !app.store.instance_exists(&agent)? {
        return Err(fault(404, "instance_not_found"));
    }
    let session = app
        .store
        .load(&agent)
        .await
        .map_err(|_| fault(500, "session_storage_error"))?;
    Ok(Json(serde_json::to_value(session)?))
}
pub(super) async fn cancel(
    State(app): State<App>,
    Path(run): Path<String>,
) -> PResult<Json<Value>> {
    let run = app.store.canonical_id(ResourceId::Run, run)?;
    let result = app.store.cancel(&run)?;
    signal_run_cancellation(&app, &run).await;
    Ok(Json(result))
}

pub(super) async fn signal_run_cancellation(app: &App, run: &str) {
    if let Some(token) = app.cancellations.lock().await.get(run) {
        token.cancel();
    }
}

pub(super) async fn direct_run(
    State(app): State<App>,
    headers: HeaderMap,
    Json(input): Json<DirectRunRequest>,
) -> PResult<(StatusCode, Json<Value>)> {
    let instance = app
        .store
        .canonical_id(ResourceId::Instance, input.instance_id)?;
    Ok((
        StatusCode::ACCEPTED,
        Json(
            app.store
                .queue_direct_run(&instance, &input.input, key(&headers)?, None)?,
        ),
    ))
}

pub(super) async fn run_approval(
    State(app): State<App>,
    Path(run): Path<String>,
    headers: HeaderMap,
    Json(input): Json<RunApprovalRequest>,
) -> PResult<Json<Value>> {
    let run = app.store.canonical_id(ResourceId::Run, run)?;
    Ok(Json(app.store.decide_run_approval(
        &run,
        &input.id,
        input.allow,
        key(&headers)?,
    )?))
}
pub(super) async fn patch_preset(
    State(app): State<App>,
    Path((name, version)): Path<(String, String)>,
    Json(input): Json<ant3_platform::presets::PresetPatch>,
) -> PResult<Json<ant3_plugin_api::execution::Configuration>> {
    Ok(Json(app.store.patch_preset(&name, &version, input)?))
}

pub(super) async fn preset_configuration(
    State(app): State<App>,
    Path((name, version)): Path<(String, String)>,
    Json(input): Json<ant3_plugin_api::execution::Configuration>,
) -> PResult<Json<ant3_plugin_api::execution::Configuration>> {
    Ok(Json(
        app.store
            .update_preset_configuration(&name, &version, input)?,
    ))
}

pub(super) async fn preset_delete(
    State(app): State<App>,
    Path((name, version)): Path<(String, String)>,
) -> PResult<Json<Value>> {
    Ok(Json(app.store.delete_preset(&name, &version)?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ProviderForm {
    protocol: Protocol,
    model: String,
    base_url: String,
    api_key: Option<String>,
}
pub(super) async fn save_provider(
    State(app): State<App>,
    Json(input): Json<ProviderForm>,
) -> PResult<Json<Value>> {
    app.store.save_model_provider(
        input.protocol,
        input.model.trim().to_owned(),
        input.base_url.trim().to_owned(),
        input.api_key,
    )?;
    Ok(Json(json!({"saved":true})))
}
use ant3_platform::storage::sqlite::ModelServiceInput;
use ant3_plugin_api::model::ModelSelection;

pub(super) async fn model_services(State(app): State<App>) -> PResult<Json<Value>> {
    let models = app.store.configured_models(&app.models).1;
    let managed = app.store.model_services()?;
    Ok(Json(json!({
        "model_services": managed,
        "effective_model_services": app.store.effective_model_services(&managed),
        "model_configured": models.default_provider().is_some(),
    })))
}

#[derive(serde::Deserialize)]
#[serde(untagged, deny_unknown_fields)]
pub(super) enum ServiceChange {
    Save(Box<ModelServiceInput>),
    Import { import_startup: String },
}

pub(super) async fn save_model_service(
    State(app): State<App>,
    Json(input): Json<ServiceChange>,
) -> PResult<Json<Value>> {
    match input {
        ServiceChange::Save(input) => app.store.save_model_service(*input)?,
        ServiceChange::Import { import_startup } => {
            app.store.import_startup_model(&import_startup)?
        }
    }
    model_services(State(app)).await
}

pub(super) async fn default_model_service(
    State(app): State<App>,
    Path(id): Path<String>,
) -> PResult<Json<Value>> {
    app.store.update_model_service(&id, false)?;
    model_services(State(app)).await
}

pub(super) async fn select_model_service(
    State(app): State<App>,
    Path(id): Path<String>,
    Json(selection): Json<ModelSelection>,
) -> PResult<Json<Value>> {
    app.store.select_model_service(&id, &selection)?;
    model_services(State(app)).await
}

pub(super) async fn delete_model_service(
    State(app): State<App>,
    Path(id): Path<String>,
) -> PResult<Json<Value>> {
    app.store.update_model_service(&id, true)?;
    model_services(State(app)).await
}

pub(super) async fn discover_service_models(
    State(app): State<App>,
    Json(input): Json<ModelServiceInput>,
) -> PResult<Json<Vec<String>>> {
    Ok(Json(
        ant3_platform::worker_runtime::discover_model_service(&app.store, input).await?,
    ))
}

pub(super) async fn discover_service_model_catalog(
    State(app): State<App>,
    Json(input): Json<ModelServiceInput>,
) -> PResult<Json<Vec<ant3_models::DiscoveredModel>>> {
    Ok(Json(
        ant3_platform::worker_runtime::discover_model_service_catalog(&app.store, input).await?,
    ))
}

pub(super) async fn test_model_service(
    State(app): State<App>,
    Json(input): Json<ModelServiceInput>,
) -> PResult<Json<Value>> {
    ant3_platform::worker_runtime::test_model_service(&app.store, input).await?;
    Ok(Json(json!({"connected":true})))
}

pub(super) async fn settings_catalog(
    State(app): State<App>,
    axum::Extension(language): axum::Extension<Language>,
    executors: Option<axum::Extension<AcpSource>>,
) -> PResult<Json<Value>> {
    let executors = executors
        .as_deref()
        .map(AcpSource::snapshot)
        .unwrap_or_default();
    let managed = app.store.model_services()?;
    Ok(Json(json!({
        "presets": app.store.preset_catalog(language)?,
        "tool_options": tool_options(&app.store)?,
        "skill_options": skill_options(&app.store.user_skill_names()?),
        "models": app.store.configured_models(&app.models).1.describe(),
        "model_services": managed,
        "effective_model_services": app.store.effective_model_services(&managed),
        "plugins": app.store.list("plugins")?,
        "core_plugin": app.store.core_status()?,
        "agent_executors": executors.ids().collect::<Vec<_>>(),
        "agents": executors.display(),
        "agent_connections": agent_connections(&app.store, &executors)?,
    })))
}

fn agent_connections(
    store: &ant3_platform::store::Store,
    executors: &AcpExecutors,
) -> PResult<std::collections::BTreeMap<String, bool>> {
    Ok(store
        .acp_provider_connections()?
        .into_iter()
        .filter(|(id, _)| executors.contains(id))
        .collect())
}

pub(super) async fn settings(State(app): State<App>) -> PResult<Json<Value>> {
    Ok(Json(app.store.colony_settings_view(app.store.settings()?)?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct CoreActivation {
    enabled: bool,
}

pub(super) async fn core_plugin(State(app): State<App>) -> PResult<Json<Value>> {
    Ok(Json(app.store.core_status()?))
}

pub(super) async fn set_core_plugin(
    State(app): State<App>,
    Json(input): Json<CoreActivation>,
) -> PResult<Json<Value>> {
    app.store
        .update_settings(json!({"core_enabled":input.enabled}))?;
    Ok(Json(app.store.core_status()?))
}

pub(super) async fn update_settings(
    State(app): State<App>,
    Json(input): Json<Value>,
) -> PResult<Json<Value>> {
    let settings = app.store.update_settings(input)?;
    Ok(Json(app.store.colony_settings_view(settings)?))
}

pub(super) async fn events(
    State(app): State<App>,
    Query(query): Query<HashMap<String, String>>,
) -> PResult<Json<Value>> {
    let after = query
        .get("after")
        .map(|s| s.parse::<i64>())
        .transpose()
        .map_err(|_| fault(400, "invalid_cursor"))?
        .unwrap_or(0);
    let tail = query.get("tail").is_some_and(|v| v == "1" || v == "true");
    Ok(Json(json!({
        "events": if tail { app.store.latest_events(200)? } else { app.store.events(after)? }
    })))
}

pub(super) async fn run(State(app): State<App>, Path(id): Path<String>) -> PResult<Json<Value>> {
    let id = app.store.canonical_id(ResourceId::Run, id)?;
    Ok(Json(app.store.run(&id)?))
}

pub(super) async fn send_message(
    State(app): State<App>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Json(mut input): Json<ant3_platform::messaging::MessageInput>,
) -> PResult<(StatusCode, Json<Value>)> {
    for reference in [&mut input.causation_id, &mut input.correlation_id] {
        if let Some(id) = reference.take() {
            *reference = Some(app.store.canonical_id(ResourceId::Message, id)?);
        }
    }
    let id = app.store.canonical_id(ResourceId::Instance, id)?;
    Ok((
        StatusCode::ACCEPTED,
        Json(app.store.send_message(
            ant3_platform::messaging::Sender::Operator,
            &id,
            &input,
            key(&headers)?,
        )?),
    ))
}
pub(super) async fn messages(
    State(app): State<App>,
    Query(mut query): Query<ant3_platform::messaging::MessageQuery>,
) -> PResult<Json<Value>> {
    if let Some(id) = query.instance_id.take() {
        query.instance_id = Some(app.store.canonical_id(ResourceId::Instance, id)?);
    }
    Ok(Json(app.store.messages(&query)?))
}
pub(super) async fn message(
    State(app): State<App>,
    Path(id): Path<String>,
) -> PResult<Json<Value>> {
    let id = app.store.canonical_id(ResourceId::Message, id)?;
    Ok(Json(app.store.message(&id)?))
}
pub(super) async fn message_action(
    State(app): State<App>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Json(input): Json<ant3_platform::messaging::MessageAction>,
) -> PResult<Json<Value>> {
    let id = app.store.canonical_id(ResourceId::Message, id)?;
    Ok(Json(app.store.message_action(
        &id,
        &input,
        key(&headers)?,
    )?))
}

#[derive(Deserialize, Default)]
pub(super) struct WorkspaceQuery {
    #[serde(default)]
    offset: usize,
    #[serde(default)]
    path: String,
}
#[derive(Deserialize)]
pub(super) struct ChangesQuery {
    task_id: Option<String>,
    path: Option<String>,
    before: Option<i64>,
}
pub(super) async fn workspace_changes(
    State(app): State<App>,
    Query(q): Query<ChangesQuery>,
) -> PResult<Json<Value>> {
    Ok(Json(app.store.workspace_changes(
        q.task_id.as_deref(),
        q.path.as_deref(),
        q.before,
    )?))
}
pub(super) async fn workspace_previous(
    State(app): State<App>,
    Path(seq): Path<i64>,
) -> PResult<Response> {
    download(move || app.store.workspace_previous_bytes(seq)).await
}

pub(super) async fn workspace_catalog(State(app): State<App>) -> PResult<Json<Value>> {
    Ok(Json(app.store.workspace_catalog()?))
}
pub(super) async fn workspace_files(
    State(app): State<App>,
    Path(id): Path<String>,
    Query(q): Query<WorkspaceQuery>,
) -> PResult<Json<Value>> {
    let id = app.store.canonical_id(ResourceId::Instance, id)?;
    Ok(Json(ant3_platform::worker_runtime::workspace_page(
        &app.worker_host,
        &id,
        &q.path,
        q.offset,
    )?))
}
pub(super) async fn workspace_file(
    State(app): State<App>,
    Path(id): Path<String>,
    Query(q): Query<WorkspaceQuery>,
) -> PResult<Json<Value>> {
    let id = app.store.canonical_id(ResourceId::Instance, id)?;
    Ok(Json(ant3_platform::worker_runtime::workspace_read(
        &app.worker_host,
        &id,
        &q.path,
    )?))
}
#[derive(Deserialize)]
pub(super) struct DeliveryQuery {
    before: Option<i64>,
}

pub(super) async fn completed_work(
    group: Option<axum::Extension<super::workshop::Group>>,
    State(app): State<App>,
    Query(query): Query<DeliveryQuery>,
) -> PResult<Json<Value>> {
    if let Some(group) = group {
        return Ok(Json(group.deliveries(
            &app.store,
            super::workshop::Library::Work,
            query.before,
        )?));
    }
    Ok(Json(app.store.completed_work(query.before)?))
}

pub(super) async fn published_files(
    group: Option<axum::Extension<super::workshop::Group>>,
    State(app): State<App>,
    Query(query): Query<DeliveryQuery>,
) -> PResult<Json<Value>> {
    if let Some(group) = group {
        return Ok(Json(group.deliveries(
            &app.store,
            super::workshop::Library::Files,
            query.before,
        )?));
    }
    Ok(Json(app.store.published_files(query.before)?))
}

pub(super) async fn workspace_artifacts(
    group: Option<axum::Extension<super::workshop::Group>>,
    State(app): State<App>,
) -> PResult<Json<Value>> {
    if let Some(group) = group {
        return Ok(Json(group.artifacts(&app.store)?));
    }
    Ok(Json(app.store.workspace_artifacts()?))
}

#[derive(Deserialize)]
pub(super) struct ArtifactQuery {
    pub(super) download: Option<bool>,
}

pub(super) async fn workspace_artifact(
    State(app): State<App>,
    Path(id): Path<String>,
    Query(query): Query<ArtifactQuery>,
) -> PResult<Response> {
    let id = app.store.canonical_id(ResourceId::Artifact, id)?;
    if query.download == Some(true) {
        return download(move || app.store.workspace_artifact_bytes(&id)).await;
    }
    Ok(Json(app.store.workspace_artifact(&id)?).into_response())
}

pub(super) async fn download(
    load: impl FnOnce() -> ant3_storage::error::PResult<Vec<u8>> + Send + 'static,
) -> PResult<Response> {
    let bytes = tokio::task::spawn_blocking(load)
        .await
        .map_err(|_| fault(500, "file_read_failed"))??;
    Ok((
        [
            (axum::http::header::CONTENT_TYPE, "application/octet-stream"),
            (axum::http::header::CONTENT_DISPOSITION, "attachment"),
            (axum::http::header::CACHE_CONTROL, "no-store"),
        ],
        bytes,
    )
        .into_response())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct HatchAntRequest {
    preset_name: String,
    #[serde(default)]
    preset_version: Option<String>,
}

pub(super) async fn list_ants(State(app): State<App>) -> PResult<Json<Value>> {
    let ants = app.store.list_ants()?;
    Ok(Json(json!({ "ants": ants })))
}

pub(super) async fn hatch_ant(
    State(app): State<App>,
    Json(input): Json<HatchAntRequest>,
) -> PResult<Json<Value>> {
    let ant = app
        .store
        .hatch_ant(&input.preset_name, input.preset_version.as_deref())?;
    Ok(Json(json!({ "ant": ant })))
}

pub(super) async fn retire_ant(
    State(app): State<App>,
    Path(id): Path<String>,
) -> PResult<Json<Value>> {
    let ant = app.store.retire_ant(&id)?;
    Ok(Json(json!({ "ant": ant })))
}
