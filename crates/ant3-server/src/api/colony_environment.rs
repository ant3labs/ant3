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

#[derive(Deserialize, Default)]
#[serde(default)]
pub(super) struct MemoryScopeQuery {
    scope: Option<String>,
}

fn matches_memory_scope(id: &str, scope: Option<&str>) -> bool {
    match scope {
        Some("colony") => id.starts_with("colony-"),
        _ => !id.starts_with("colony-"),
    }
}

pub(super) async fn memory_documents(
    State(app): State<App>,
    Query(query): Query<MemoryScopeQuery>,
) -> PResult<Json<Vec<MemoryDocument>>> {
    let docs = app
        .store
        .colony_memory_documents()?
        .into_iter()
        .filter(|doc| matches_memory_scope(&doc.id, query.scope.as_deref()))
        .collect();
    Ok(Json(docs))
}

pub(super) async fn update_memory_document(
    State(app): State<App>,
    Path(id): Path<String>,
    Json(input): Json<MemoryUpdate>,
) -> PResult<Json<Vec<MemoryDocument>>> {
    let is_colony = id.starts_with("colony-");
    let docs = app
        .store
        .update_colony_memory(&id, input)?
        .into_iter()
        .filter(|doc| doc.id.starts_with("colony-") == is_colony)
        .collect();
    Ok(Json(docs))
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
    let is_colony = id.starts_with("colony-");
    let docs = app
        .store
        .remove_colony_memory(&id, input.revision)?
        .into_iter()
        .filter(|doc| doc.id.starts_with("colony-") == is_colony)
        .collect();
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
    scope: Option<String>,
}

fn matches_knowledge_scope(item_scope: Option<&str>, requested: Option<&str>) -> bool {
    match requested {
        Some("workshop") => item_scope == Some("workshop"),
        Some("colony") => item_scope != Some("workshop"),
        _ => true,
    }
}

pub(super) async fn colony_memory_entries(
    State(app): State<App>,
    Query(input): Query<KnowledgeQuery>,
) -> PResult<Json<Vec<ant3_platform::colony_knowledge::MemoryEntry>>> {
    let entries = app
        .store
        .colony_memory_entries(&input.q, input.offset)?
        .into_iter()
        .filter(|entry| matches_knowledge_scope(entry.item.scope.as_deref(), input.scope.as_deref()))
        .collect();
    Ok(Json(entries))
}

pub(super) async fn knowledge(
    State(app): State<App>,
    Query(input): Query<KnowledgeQuery>,
) -> PResult<Json<Vec<ant3_platform::colony_knowledge::Item>>> {
    let items = app
        .store
        .knowledge(&input.q, input.offset)?
        .into_iter()
        .filter(|item| matches_knowledge_scope(item.scope.as_deref(), input.scope.as_deref()))
        .collect();
    Ok(Json(items))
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
