use super::*;
use ant3_platform::colony_environment::{Folder, Search};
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

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Add {
    paths: Vec<PathBuf>,
}

pub(super) async fn folders(State(app): State<App>) -> PResult<Json<Vec<Folder>>> {
    Ok(Json(app.store.colony_folders()?))
}

pub(super) async fn add(
    State(app): State<App>,
    Json(input): Json<Add>,
) -> PResult<Json<Vec<Folder>>> {
    let folders = tokio::task::spawn_blocking(move || app.store.add_colony_folders(input.paths))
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
