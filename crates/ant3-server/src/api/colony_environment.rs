use super::*;
use ant3_platform::colony_environment::{MemoryDocument, MemoryUpdate};
use ant3_plugin_api::environment::{Folder, Search};
use std::path::PathBuf;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Memory {
    text: String,
}

pub(super) async fn memory(State(app): State<App>) -> PResult<Json<String>> {
    Ok(Json(app.store.colony_memory()?))
}

pub(super) async fn save_memory(
    State(app): State<App>,
    Json(input): Json<Memory>,
) -> PResult<Json<String>> {
    app.store.save_colony_memory(&input.text)?;
    Ok(Json(input.text))
}

pub(super) async fn memory_documents(State(app): State<App>) -> PResult<Json<Vec<MemoryDocument>>> {
    Ok(Json(app.store.colony_memory_documents()?))
}

pub(super) async fn update_memory_document(
    State(app): State<App>,
    Path(id): Path<String>,
    Json(input): Json<MemoryUpdate>,
) -> PResult<Json<Vec<MemoryDocument>>> {
    Ok(Json(app.store.update_colony_memory(&id, input)?))
}

#[derive(Deserialize)]
pub(super) struct MemoryRevision {
    revision: i64,
}

pub(super) async fn delete_memory_document(
    State(app): State<App>,
    Path(id): Path<String>,
    Query(input): Query<MemoryRevision>,
) -> PResult<Json<Vec<MemoryDocument>>> {
    Ok(Json(app.store.remove_colony_memory(&id, input.revision)?))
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
}

pub(super) async fn colony_memory_entries(
    State(app): State<App>,
    Query(input): Query<KnowledgeQuery>,
) -> PResult<Json<Vec<ant3_platform::colony_knowledge::MemoryEntry>>> {
    Ok(Json(
        app.store.colony_memory_entries(&input.q, input.offset)?,
    ))
}

pub(super) async fn knowledge(
    State(app): State<App>,
    Query(input): Query<KnowledgeQuery>,
) -> PResult<Json<Vec<ant3_platform::colony_knowledge::Item>>> {
    Ok(Json(app.store.knowledge(&input.q, input.offset)?))
}

pub(super) async fn change_knowledge(
    State(app): State<App>,
    Path(id): Path<String>,
    Json(input): Json<ant3_platform::colony_knowledge::Change>,
) -> PResult<Json<bool>> {
    if id.starts_with("shared-") {
        return Err(fault(403, "memory_read_only"));
    }
    app.store.change_knowledge(&id, input)?;
    Ok(Json(true))
}
