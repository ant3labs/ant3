use super::*;
use ant3_platform::storage::ids::ResourceId;
use axum::response::sse::{Event, KeepAlive, Sse};
use futures_util::stream::unfold;
use std::{collections::VecDeque, convert::Infallible, time::Duration};

#[derive(Deserialize)]
pub(super) struct FeedQuery {
    root_id: Option<String>,
    after: Option<i64>,
    before: Option<i64>,
    milestones: Option<bool>,
}
pub(super) async fn history(
    State(app): State<App>,
    axum::Extension(language): axum::Extension<Language>,
    Query(q): Query<FeedQuery>,
) -> PResult<Json<Value>> {
    let root_id = q
        .root_id
        .map(|id| app.store.canonical_id(ResourceId::Task, id))
        .transpose()?;
    let after = q.after.filter(|cursor| *cursor >= 0 && q.before.is_none());
    let milestones = q.milestones.unwrap_or_default();
    let mut page =
        app.store
            .chat_activity_in(root_id.as_deref(), after, q.before, milestones, language)?;
    if let Some(after) = after {
        let incremental = page["cursor"]
            .as_i64()
            .is_some_and(|cursor| cursor >= after);
        if !incremental {
            page =
                app.store
                    .chat_activity_in(root_id.as_deref(), None, None, milestones, language)?;
        }
        page["incremental"] = json!(incremental);
    }
    Ok(Json(page))
}
pub(super) async fn stream(
    State(app): State<App>,
    axum::Extension(language): axum::Extension<Language>,
    shutdown: Option<axum::Extension<ant3_plugin_api::CancellationToken>>,
    headers: HeaderMap,
    Query(q): Query<FeedQuery>,
) -> PResult<Response> {
    let root_id = q
        .root_id
        .map(|id| app.store.canonical_id(ResourceId::Task, id))
        .transpose()?;
    let cursor = headers
        .get("last-event-id")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<i64>().ok())
        .or(q.after)
        .unwrap_or(0)
        .max(0);
    let stop = shutdown.map(|s| s.0).unwrap_or_default();
    let state = (
        app.store,
        root_id,
        cursor,
        VecDeque::<Value>::new(),
        stop,
        false,
    );
    let milestones = q.milestones.unwrap_or_default();
    let feed = unfold(
        state,
        move |(store, root, mut cursor, mut queue, stop, greeted)| async move {
            if !greeted {
                // Write a first frame immediately so clients waiting for the body see the
                // stream open instead of treating the connection as lost until the next event.
                let hello = Event::default().comment("connected");
                return Some((
                    Ok::<_, Infallible>(hello),
                    (store, root, cursor, queue, stop, true),
                ));
            }
            loop {
                if stop.is_cancelled() {
                    return None;
                }
                if let Some(event) = queue.pop_front() {
                    let seq = event["seq"].as_i64().unwrap_or(cursor);
                    if queue
                        .front()
                        .is_none_or(|next| next["seq"].as_i64() != Some(seq))
                    {
                        cursor = seq;
                    }
                    let output = Event::default()
                        .event("activity")
                        .id(cursor.to_string())
                        .data(event.to_string());
                    return Some((
                        Ok::<_, Infallible>(output),
                        (store, root, cursor, queue, stop, true),
                    ));
                }
                match store.chat_activity_in(
                    root.as_deref(),
                    Some(cursor),
                    None,
                    milestones,
                    language,
                ) {
                    Ok(chunk) => {
                        queue.extend(chunk["events"].as_array().into_iter().flatten().cloned());
                        if !queue.is_empty() {
                            continue;
                        }
                        cursor = chunk["cursor"].as_i64().unwrap_or(cursor);
                    }
                    Err(_) => {
                        let error = Event::default()
                            .event("read-error")
                            .data(language.text("无法读取执行动态，正在重试"));
                        tokio::select! {_=stop.cancelled()=>return None,_=tokio::time::sleep(Duration::from_secs(1))=>{}}
                        return Some((Ok(error), (store, root, cursor, queue, stop, true)));
                    }
                }
                tokio::select! {_=stop.cancelled()=>return None,_=tokio::time::sleep(Duration::from_millis(60))=>{}}
            }
        },
    );
    Ok(Sse::new(feed)
        .keep_alive(KeepAlive::new().interval(Duration::from_secs(10)))
        .into_response())
}

#[derive(Deserialize)]
pub(super) struct ChannelMessage {
    text: String,
    reply_to: Option<i64>,
}

#[derive(Deserialize)]
pub(super) struct MessageQuery {
    before: Option<i64>,
    include_tasks: Option<bool>,
}

pub(super) async fn messages(
    State(app): State<App>,
    Query(q): Query<MessageQuery>,
) -> PResult<Json<Value>> {
    let page = if q.include_tasks.unwrap_or(false) {
        app.store.channel_conversation(q.before)?
    } else {
        app.store.channel_messages(q.before)?
    };
    Ok(Json(page))
}

pub(super) async fn post_message(
    State(app): State<App>,
    headers: HeaderMap,
    Json(msg): Json<ChannelMessage>,
) -> PResult<Json<Value>> {
    Ok(Json(app.store.post_channel_message(
        super::handlers::key(&headers)?,
        &msg.text,
        msg.reply_to,
    )?))
}


#[derive(Deserialize)]
pub(super) struct WorkshopMessage {
    text: String,
    #[serde(default)]
    schedule_task_id: Option<String>,
}

pub(super) async fn workshop_message(
    State(app): State<App>,
    headers: HeaderMap,
    Json(msg): Json<WorkshopMessage>,
) -> PResult<Json<Value>> {
    Ok(Json(app.store.queue_workshop_message_with_schedule(
        super::handlers::key(&headers)?,
        &msg.text,
        &[],
        msg.schedule_task_id.as_deref(),
    )?))
}

pub(super) async fn workshop_upload(
    State(app): State<App>,
    headers: HeaderMap,
    multipart: axum::extract::Multipart,
) -> PResult<Json<Value>> {
    let key = super::handlers::key(&headers)?.to_owned();
    let (_, body, files) = super::handlers::read_upload(multipart, &["workshop"]).await?;
    if files.is_empty() {
        return Err(fault(400, "invalid_task_attachment"));
    }
    let message: WorkshopMessage =
        serde_json::from_slice(&body).map_err(|_| fault(400, "invalid_channel_message"))?;
    let receipt = tokio::task::spawn_blocking(move || {
        app.store.queue_workshop_message_with_schedule(
            &key,
            &message.text,
            &files,
            message.schedule_task_id.as_deref(),
        )
    })
    .await
    .map_err(|_| fault(500, "channel_message_missing"))??;
    Ok(Json(receipt))
}

pub(super) async fn workshop_attachment(
    State(app): State<App>,
    Path(seq): Path<i64>,
    Query(query): Query<super::handlers::BoardTaskQuery>,
) -> PResult<Response> {
    let position = query
        .attachment
        .ok_or_else(|| fault(400, "invalid_task_attachment"))?;
    super::handlers::download(move || app.store.workshop_attachment(seq, position)).await
}

#[derive(Deserialize)]
pub(super) struct WorkshopConfirmation {
    run_id: String,
    text: String,
}

pub(super) async fn confirm_workshop_collaboration(
    State(app): State<App>,
    Json(input): Json<WorkshopConfirmation>,
) -> PResult<(StatusCode, Json<Value>)> {
    let run = app.store.canonical_id(ResourceId::Run, input.run_id)?;
    Ok((
        StatusCode::CREATED,
        Json(app.store.confirm_workshop_collaboration(&run, &input.text)?),
    ))
}

#[derive(Deserialize)]
pub(super) struct WorkshopBackgroundTaskInput {
    run_id: String,
    title: Option<String>,
    instructions: String,
}

pub(super) async fn dispatch_workshop_background_task(
    State(app): State<App>,
    headers: HeaderMap,
    Json(input): Json<WorkshopBackgroundTaskInput>,
) -> PResult<(StatusCode, Json<Value>)> {
    let run = app.store.canonical_id(ResourceId::Run, input.run_id)?;
    let key = super::handlers::key(&headers)?;
    Ok((
        StatusCode::CREATED,
        Json(app.store.dispatch_workshop_background_task(
            &run,
            input.title.as_deref(),
            &input.instructions,
            key,
        )?),
    ))
}

pub(super) async fn cancel_workshop_run(
    State(app): State<App>,
    Path(run): Path<String>,
) -> PResult<Json<Value>> {
    let run = app.store.canonical_id(ResourceId::Run, run)?;
    let result = app.store.cancel_workshop_run(&run)?;
    handlers::signal_run_cancellation(&app, &run).await;
    Ok(Json(result))
}

#[derive(Deserialize)]
pub(super) struct WorkshopSteer {
    text: String,
}

pub(super) async fn steer_workshop_run(
    State(app): State<App>,
    Path(run): Path<String>,
    headers: HeaderMap,
    Json(input): Json<WorkshopSteer>,
) -> PResult<Json<Value>> {
    let run = app.store.canonical_id(ResourceId::Run, run)?;
    let key = super::handlers::key(&headers)?;
    Ok(Json(app.store.steer_workshop_run(&run, key, &input.text)?))
}

#[derive(Deserialize)]
pub(super) struct WorkshopPromote {
    target_run_id: String,
}

pub(super) async fn promote_workshop_turn(
    State(app): State<App>,
    Path(run): Path<String>,
    headers: HeaderMap,
    Json(input): Json<WorkshopPromote>,
) -> PResult<Json<Value>> {
    let queued = app.store.canonical_id(ResourceId::Run, run)?;
    let target = app.store.canonical_id(ResourceId::Run, input.target_run_id)?;
    let key = super::handlers::key(&headers)?;
    Ok(Json(app.store.promote_workshop_turn_to_steer(&queued, &target, key)?))
}
