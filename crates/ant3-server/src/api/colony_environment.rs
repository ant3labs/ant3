use super::*;
use ant3_platform::colony_environment::{MemoryDocument, MemoryUpdate};
use ant3_plugin_api::context::RecordScope;
use ant3_plugin_api::environment::{Folder, Search};
use std::path::PathBuf;

#[derive(Deserialize, Default)]
#[serde(default)]
pub(super) struct MemoryListQuery {
    scope: Option<RecordScope>,
    q: Option<String>,
    limit: Option<usize>,
    offset: Option<usize>,
}

pub(super) async fn memory_documents(
    State(app): State<App>,
    Query(query): Query<MemoryListQuery>,
) -> PResult<Json<Vec<MemoryDocument>>> {
    let scope = query.scope.unwrap_or(RecordScope::Personal);
    let docs = app.store.list_memory_documents(
        scope,
        query.q.as_deref(),
        query.limit.unwrap_or(200),
        query.offset.unwrap_or(0),
    )?;
    Ok(Json(docs))
}

pub(super) async fn update_memory_document(
    State(app): State<App>,
    Path(id): Path<String>,
    Json(input): Json<MemoryUpdate>,
) -> PResult<Json<Vec<MemoryDocument>>> {
    let docs = app.store.save_memory_document(&id, input)?;
    Ok(Json(docs))
}

#[derive(Deserialize)]
pub(super) struct MemoryDeleteQuery {
    revision: i64,
    #[serde(default)]
    scope: Option<RecordScope>,
}

pub(super) async fn delete_memory_document(
    State(app): State<App>,
    Path(id): Path<String>,
    Query(input): Query<MemoryDeleteQuery>,
) -> PResult<Json<Vec<MemoryDocument>>> {
    let docs = app
        .store
        .delete_memory_document(&id, input.revision, input.scope)?;
    Ok(Json(docs))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Add {
    paths: Vec<PathBuf>,
}

pub(super) async fn folders(State(app): State<App>) -> PResult<Json<Vec<Folder>>> {
    Ok(Json(app.store.colony_folders()?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Browse {
    path: Option<PathBuf>,
    #[serde(default)]
    offset: usize,
}

pub(super) async fn browse(
    shutdown: Option<axum::Extension<ant3_plugin_api::CancellationToken>>,
    Json(input): Json<Browse>,
) -> PResult<Json<Value>> {
    let shutdown = shutdown.map(|s| s.0).unwrap_or_default();
    Ok(Json(
        ant3_platform::worker_runtime::browse_colony_folders(input.path, input.offset, &shutdown)
            .await?,
    ))
}

pub(super) async fn add(
    State(app): State<App>,
    shutdown: Option<axum::Extension<ant3_plugin_api::CancellationToken>>,
    Json(input): Json<Add>,
) -> PResult<Json<Vec<Folder>>> {
    let shutdown = shutdown.map(|s| s.0).unwrap_or_default();
    let folders = ant3_platform::worker_runtime::add_colony_folders(
        &app.worker_host,
        input.paths,
        &shutdown,
    )
    .await?;
    Ok(Json(folders))
}

pub(super) async fn remove(
    State(app): State<App>,
    Path(id): Path<String>,
) -> PResult<Json<Vec<Folder>>> {
    Ok(Json(app.store.remove_colony_folder(&id)?))
}

pub(super) async fn rescan(
    State(app): State<App>,
    Path(id): Path<String>,
) -> PResult<Json<Vec<Folder>>> {
    Ok(Json(app.store.queue_colony_scan(&id)?))
}

pub(super) async fn search(
    State(app): State<App>,
    Query(search): Query<Search>,
) -> PResult<Json<Value>> {
    let result = tokio::task::spawn_blocking(move || app.store.colony_environment_search(&search))
        .await
        .map_err(|_| fault(500, "colony_search_unavailable"))??;
    Ok(Json(result))
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub(super) struct KnowledgeQuery {
    q: String,
    offset: usize,
    scope: Option<RecordScope>,
}

pub(super) async fn knowledge(
    State(app): State<App>,
    Query(input): Query<KnowledgeQuery>,
) -> PResult<Json<Vec<ant3_platform::colony_knowledge::Item>>> {
    let items = app
        .store
        .list_knowledge_items(input.scope, &input.q, input.offset)?;
    Ok(Json(items))
}

pub(super) async fn change_knowledge(
    State(app): State<App>,
    Path(id): Path<String>,
    Json(input): Json<ant3_platform::colony_knowledge::Change>,
) -> PResult<Json<bool>> {
    app.store.change_knowledge(&id, input)?;
    Ok(Json(true))
}
