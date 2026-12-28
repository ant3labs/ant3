use super::*;

pub(super) async fn overview(State(app): State<App>) -> PResult<Json<Value>> {
    Ok(Json(app.store.diagnostics_overview()?))
}

pub(super) async fn backup(State(app): State<App>) -> PResult<Json<Value>> {
    let store = app.store.clone();
    let value = tokio::task::spawn_blocking(move || store.backup_database())
        .await
        .map_err(|_| fault(500, "backup_task_failed"))??;
    Ok(Json(value))
}
