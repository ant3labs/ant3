//! HTTP APIs allowing clients to inject ACP provider configs, connection checks,
//! and imported external agent sessions into the kernel-owned database.

use super::{ApiError, App, PResult, fault};
use crate::desktop_acp::{PROVIDERS, Provider, executor_config};
use ant3_storage::repositories::imported_history::ImportSessionRecord;
use axum::{
    Json,
    extract::{Query, State},
};
use serde::Deserialize;
use serde_json::{Value, json};

const PROVIDER_CHECKS_KEY: &str = "acp_provider_checks";

pub(super) async fn get_acp_providers(State(app): State<App>) -> PResult<Json<Value>> {
    let raw = app.store.setting_raw(PROVIDERS)?;
    let providers: Value = match raw {
        Some(text) => serde_json::from_str(&text).unwrap_or_else(|_| json!([])),
        None => json!([]),
    };
    Ok(Json(providers))
}

pub(super) async fn save_acp_providers(
    State(app): State<App>,
    Json(providers): Json<Vec<Provider>>,
) -> PResult<Json<Value>> {
    executor_config(&providers).map_err(|error| ApiError(400, error.to_string()))?;
    let serialized = serde_json::to_string(&providers)?;
    app.store.save_setting_raw(PROVIDERS, &serialized)?;
    Ok(Json(serde_json::to_value(&providers)?))
}

pub(super) async fn get_acp_provider_checks(State(app): State<App>) -> PResult<Json<Value>> {
    let raw = app.store.setting_raw(PROVIDER_CHECKS_KEY)?;
    let checks: Value = match raw {
        Some(text) => serde_json::from_str(&text).unwrap_or_else(|_| json!({})),
        None => json!({}),
    };
    Ok(Json(checks))
}

pub(super) async fn save_acp_provider_checks(
    State(app): State<App>,
    Json(checks): Json<Value>,
) -> PResult<Json<Value>> {
    if !checks.is_object() {
        return Err(fault(400, "invalid_acp_provider_checks"));
    }
    let serialized = serde_json::to_string(&checks)?;
    app.store.save_setting_raw(PROVIDER_CHECKS_KEY, &serialized)?;
    Ok(Json(checks))
}

#[derive(Deserialize)]
pub(super) struct ImportedSessionsQuery {
    provider: String,
    #[serde(default)]
    source: Option<String>,
    #[serde(default)]
    keys_only: bool,
}

#[derive(Deserialize)]
pub(super) struct ImportedSessionMessagesQuery {
    provider: String,
    source: String,
    id: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ImportSessionsPayload {
    sessions: Vec<ImportSessionRecord>,
}

pub(super) async fn list_imported_sessions(
    State(app): State<App>,
    Query(query): Query<ImportedSessionsQuery>,
) -> PResult<Json<Value>> {
    if query.keys_only {
        let keys: Vec<[String; 2]> = app
            .store
            .imported_session_keys(&query.provider)?
            .into_iter()
            .map(|(source, id)| [source, id])
            .collect();
        return Ok(Json(json!({ "keys": keys })));
    }
    let Some(source) = query.source.as_deref() else {
        return Err(fault(400, "imported_session_source_required"));
    };
    let sessions = app.store.imported_sessions(&query.provider, source)?;
    Ok(Json(json!({ "sessions": sessions })))
}

pub(super) async fn import_sessions(
    State(app): State<App>,
    Json(payload): Json<ImportSessionsPayload>,
) -> PResult<Json<Value>> {
    let inserted = app.store.insert_imported_sessions(&payload.sessions)?;
    Ok(Json(json!({ "inserted": inserted })))
}

pub(super) async fn get_imported_session_messages(
    State(app): State<App>,
    Query(query): Query<ImportedSessionMessagesQuery>,
) -> PResult<Json<Value>> {
    let messages = app
        .store
        .imported_session_messages(&query.provider, &query.source, &query.id)?;
    Ok(Json(json!({ "messages": messages })))
}
