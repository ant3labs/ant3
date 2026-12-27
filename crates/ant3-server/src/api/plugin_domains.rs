use super::*;
use ant3_plugin_api::storage::{DomainFilter, DomainOrder, DomainQuery};
use serde_json::Map;
use std::collections::HashMap;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct DomainCreateBody {
    #[serde(default)]
    workshop_id: Option<String>,
    #[serde(default)]
    id: Option<String>,
    values: Value,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct DomainUpdateBody {
    #[serde(default)]
    workshop_id: Option<String>,
    #[serde(default)]
    expected_revision: Option<u64>,
    values: Value,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct DomainDeleteBody {
    #[serde(default)]
    workshop_id: Option<String>,
    #[serde(default)]
    expected_revision: Option<u64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct DomainQueryBody {
    #[serde(default)]
    workshop_id: Option<String>,
    #[serde(default)]
    filters: Vec<DomainFilter>,
    #[serde(default)]
    order: Vec<DomainOrder>,
    #[serde(default)]
    limit: Option<usize>,
    #[serde(default)]
    offset: Option<usize>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct DomainUninstallBody {
    cleanup: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct DomainViewBody {
    reader_plugin_id: String,
    view_name: String,
    columns: Vec<String>,
}

fn values_object(values: Value) -> PResult<Map<String, Value>> {
    values
        .as_object()
        .cloned()
        .ok_or_else(|| fault(400, "invalid_domain_input"))
}

fn domain_status(code: &str) -> u16 {
    if code.ends_with("_not_found") {
        return 404;
    }
    if matches!(
        code,
        "domain_revision_conflict"
            | "domain_unique_conflict"
            | "domain_record_exists"
            | "domain_quota_exceeded"
            | "domain_schema_conflict"
            | "domain_schema_downgrade"
            | "domain_migration_unsupported"
            | "domain_migration_requires_default"
            | "domain_scope_change_unsupported"
            | "plugin_domain_not_found"
            | "plugin_domain_view_not_found"
            | "plugin_enabled"
    ) {
        return 409;
    }
    if code.contains("permission") || code == "action_permission_denied" {
        return 403;
    }
    if code.starts_with("invalid_")
        || code.starts_with("domain_field_")
        || code.starts_with("domain_scope_")
        || code.starts_with("domain_workshop_")
        || code.starts_with("invalid_domain_")
        || code.starts_with("invalid_snippet_")
    {
        return 400;
    }
    500
}

fn plugin_action_error(code: String) -> ApiError {
    let status = match code.as_str() {
        "plugin_disabled" => 409,
        "plugin_not_found" | "action_not_declared" | "action_handler_missing" => 404,
        _ => domain_status(&code),
    };
    ApiError(status, code)
}

pub(super) async fn list_plugin_domains(
    State(app): State<App>,
    Path(id): Path<String>,
) -> PResult<Json<Value>> {
    Ok(Json(app.store.plugin_domains_view(&id)?))
}

pub(super) async fn uninstall_plugin_domain(
    State(app): State<App>,
    Path((id, domain)): Path<(String, String)>,
    Json(input): Json<DomainUninstallBody>,
) -> PResult<Json<Value>> {
    Ok(Json(app.store.uninstall_plugin_domain(
        &id,
        &domain,
        input.cleanup,
    )?))
}

pub(super) async fn create_plugin_domain_record(
    State(app): State<App>,
    Path((plugin, domain)): Path<(String, String)>,
    Json(body): Json<DomainCreateBody>,
) -> PResult<(StatusCode, Json<Value>)> {
    let values = values_object(body.values)?;
    let record = app.store.plugin_domain_create(
        &plugin,
        &domain,
        body.workshop_id.as_deref(),
        body.id.as_deref(),
        &values,
    )?;
    Ok((StatusCode::CREATED, Json(serde_json::to_value(record)?)))
}

pub(super) async fn get_plugin_domain_record(
    State(app): State<App>,
    Path((plugin, domain, id)): Path<(String, String, String)>,
    Query(query): Query<HashMap<String, String>>,
) -> PResult<Json<Value>> {
    let workshop = query.get("workshop_id").map(String::as_str);
    let record = app
        .store
        .plugin_domain_get(&plugin, &domain, workshop, &id)?
        .ok_or_else(|| fault(404, "domain_record_not_found"))?;
    Ok(Json(serde_json::to_value(record)?))
}

pub(super) async fn update_plugin_domain_record(
    State(app): State<App>,
    Path((plugin, domain, id)): Path<(String, String, String)>,
    Json(body): Json<DomainUpdateBody>,
) -> PResult<Json<Value>> {
    let values = values_object(body.values)?;
    let record = app.store.plugin_domain_update(
        &plugin,
        &domain,
        body.workshop_id.as_deref(),
        &id,
        body.expected_revision,
        &values,
    )?;
    Ok(Json(serde_json::to_value(record)?))
}

pub(super) async fn delete_plugin_domain_record(
    State(app): State<App>,
    Path((plugin, domain, id)): Path<(String, String, String)>,
    Json(body): Json<DomainDeleteBody>,
) -> PResult<Json<Value>> {
    let record = app.store.plugin_domain_delete(
        &plugin,
        &domain,
        body.workshop_id.as_deref(),
        &id,
        body.expected_revision,
    )?;
    Ok(Json(serde_json::to_value(record)?))
}

pub(super) async fn query_plugin_domain_records(
    State(app): State<App>,
    Path((plugin, domain)): Path<(String, String)>,
    Json(body): Json<DomainQueryBody>,
) -> PResult<Json<Value>> {
    let query = DomainQuery {
        filters: body.filters,
        order: body.order,
        limit: body.limit,
        offset: body.offset,
    };
    let page =
        app.store
            .plugin_domain_query(&plugin, &domain, body.workshop_id.as_deref(), &query)?;
    Ok(Json(serde_json::to_value(page)?))
}

pub(super) async fn approve_plugin_domain_view(
    State(app): State<App>,
    Path((plugin, domain)): Path<(String, String)>,
    Json(body): Json<DomainViewBody>,
) -> PResult<Json<Value>> {
    Ok(Json(app.store.approve_plugin_domain_view(
        &plugin,
        &domain,
        &body.reader_plugin_id,
        &body.view_name,
        &body.columns,
    )?))
}

pub(super) async fn revoke_plugin_domain_view(
    State(app): State<App>,
    Path((plugin, domain, reader, view)): Path<(String, String, String, String)>,
) -> PResult<Json<Value>> {
    Ok(Json(app.store.revoke_plugin_domain_view(
        &plugin, &domain, &reader, &view,
    )?))
}

pub(super) async fn invoke_plugin_action(
    State(app): State<App>,
    Path((id, action)): Path<(String, String)>,
    headers: HeaderMap,
    Json(input): Json<Value>,
) -> PResult<Json<Value>> {
    let key = super::handlers::key(&headers)?;
    let result = app
        .contributions
        .invoke(
            &id,
            &action,
            None,
            "http",
            input,
            key,
            ant3_plugin_api::CancellationToken::new(),
        )
        .await
        .map_err(plugin_action_error)?;
    Ok(Json(result))
}
