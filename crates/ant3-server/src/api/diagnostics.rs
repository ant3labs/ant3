use super::*;

pub(super) async fn overview(State(app): State<App>) -> PResult<Json<Value>> {
    Ok(Json(app.store.diagnostics_overview()?))
}

pub(super) async fn backup(State(app): State<App>) -> PResult<Json<Value>> {
    Ok(Json(app.store.backup_database()?))
}
