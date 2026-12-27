use super::*;
use ant3_platform::plugin_settings::McpConnectionInput;
use ant3_platform::worker_runtime::AcpSource;
use std::collections::BTreeSet;

fn acp_executor_ids(
    store: &ant3_platform::store::Store,
    executors: Option<&axum::Extension<AcpSource>>,
) -> PResult<Vec<String>> {
    if let Some(executors) = executors {
        return Ok(executors
            .snapshot()
            .ids()
            .map(str::to_owned)
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect());
    }
    Ok(
        ant3_platform::plugin_settings::acp_executor_ids_from_preferences(store)?
            .into_iter()
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect(),
    )
}

pub(super) async fn list_plugins(
    State(app): State<App>,
    executors: Option<axum::Extension<AcpSource>>,
) -> PResult<Json<Value>> {
    let acp = acp_executor_ids(&app.store, executors.as_ref())?;
    Ok(Json(app.store.plugin_catalog(&acp)?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct PluginToggle {
    enabled: bool,
}

pub(super) async fn set_plugin(
    State(app): State<App>,
    Path(id): Path<String>,
    executors: Option<axum::Extension<AcpSource>>,
    Json(input): Json<PluginToggle>,
) -> PResult<Json<Value>> {
    let acp = acp_executor_ids(&app.store, executors.as_ref())?;
    app.store
        .set_plugin_enabled(&id, input.enabled, !acp.is_empty())?;
    Ok(Json(app.store.plugin_catalog(&acp)?))
}

pub(super) async fn get_plugin_settings(
    State(app): State<App>,
    Path(id): Path<String>,
) -> PResult<Json<Value>> {
    Ok(Json(app.store.plugin_settings_view(&id)?))
}

pub(super) async fn save_plugin_settings(
    State(app): State<App>,
    Path((id, section)): Path<(String, String)>,
    Json(input): Json<Value>,
) -> PResult<Json<Value>> {
    Ok(Json(app.store.save_plugin_settings(&id, &section, input)?))
}

pub(super) async fn mcp_connections(State(app): State<App>) -> PResult<Json<Value>> {
    Ok(Json(json!(app.store.mcp_connections_view()?)))
}

pub(super) async fn create_mcp_connection(
    State(app): State<App>,
    Json(input): Json<McpConnectionInput>,
) -> PResult<Json<Value>> {
    Ok(Json(app.store.create_mcp_connection(&input)?))
}

pub(super) async fn update_mcp_connection(
    State(app): State<App>,
    Path(id): Path<String>,
    Json(input): Json<McpConnectionInput>,
) -> PResult<Json<Value>> {
    Ok(Json(app.store.update_mcp_connection(&id, &input)?))
}

pub(super) async fn delete_mcp_connection(
    State(app): State<App>,
    Path(id): Path<String>,
) -> PResult<Json<Value>> {
    Ok(Json(app.store.delete_mcp_connection(&id)?))
}

pub(super) async fn test_mcp_connection(
    State(app): State<App>,
    Json(input): Json<McpConnectionInput>,
) -> PResult<Json<Value>> {
    Ok(Json(app.store.test_mcp_connection_input(&input).await?))
}

pub(super) async fn test_saved_mcp_connection(
    State(app): State<App>,
    Path(id): Path<String>,
) -> PResult<Json<Value>> {
    Ok(Json(app.store.test_saved_mcp_connection(&id).await?))
}
