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

pub(super) async fn browse(Json(input): Json<Browse>) -> PResult<Json<Value>> {
    tokio::task::spawn_blocking(move || {
        const PAGE: usize = 200;
        let unavailable = || fault(400, "colony_folder_unavailable");
        let path = input
            .path
            .or_else(std::env::home_dir)
            .ok_or_else(unavailable)?;
        if !path.is_absolute() {
            return Err(fault(400, "invalid_colony_folder"));
        }
        let path = path.canonicalize().map_err(|_| unavailable())?;
        let entries = std::fs::read_dir(&path).map_err(|_| unavailable())?;
        let mut names = Vec::new();
        for entry in entries {
            let entry = entry.map_err(|_| unavailable())?;
            if let Ok(name) = entry.file_name().into_string()
                && !name.starts_with('.')
                && entry.file_type().is_ok_and(|kind| kind.is_dir())
            {
                names.push(name);
            }
        }
        names.sort_unstable();
        let end = input.offset.saturating_add(PAGE).min(names.len());
        Ok(Json(json!({
            "path": path.to_str().ok_or_else(unavailable)?,
            "parent": path.parent().and_then(std::path::Path::to_str),
            "directories": &names[input.offset.min(end)..end],
            "next_offset": (end < names.len()).then_some(end),
        })))
    })
    .await
    .map_err(|_| fault(500, "colony_folder_unavailable"))?
}

pub(super) async fn add(
    State(app): State<App>,
    Json(input): Json<Add>,
) -> PResult<Json<Vec<Folder>>> {
    let folders = tokio::task::spawn_blocking(move || {
        ant3_platform::worker_runtime::add_colony_folders(&app.worker_host, input.paths)
    })
    .await
    .map_err(|_| fault(500, "colony_folder_unavailable"))??;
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
