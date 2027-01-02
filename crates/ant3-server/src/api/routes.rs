use super::auth::guard;
use super::handlers::*;
use super::*;

pub fn router(app: App) -> Router {
    Router::new()
        .route(
            "/api/v1/chat/messages",
            get(super::chat::messages).post(super::chat::post_message),
        )
        .route(
            "/api/v1/chat/workshop/attachments/{seq}",
            get(super::chat::workshop_attachment),
        )
        .route("/api/v1/chat/workshop", post(super::chat::workshop_message))
        .route(
            "/api/v1/chat/workshop/confirm",
            post(super::chat::confirm_workshop_collaboration),
        )
        .route(
            "/api/v1/chat/workshop/background-task",
            post(super::chat::dispatch_workshop_background_task),
        )
        .route(
            "/api/v1/chat/workshop/runs/{run}/cancel",
            post(super::chat::cancel_workshop_run),
        )
        .route(
            "/api/v1/chat/workshop/runs/{run}/steer",
            post(super::chat::steer_workshop_run),
        )
        .route(
            "/api/v1/chat/workshop/runs/{run}/promote",
            post(super::chat::promote_workshop_turn),
        )
        .route("/api/chat/stream", get(super::chat::stream))
        .route("/api/chat/history", get(super::chat::history))
        .route(
            "/api/v1/presets/{name}/{version}/configuration",
            axum::routing::put(preset_configuration).patch(patch_preset),
        )
        .route(crate::link::WORKER_PATH, post(super::worker::service))
        .route(
            "/api/v1/board",
            get(board_list).layer(axum::Extension(MobileBoards::default())),
        )
        .route(
            "/api/v1/workshop/artifacts/{id}/preserve",
            post(super::workshop::transfers::preserve),
        )
        .route(
            "/api/v1/workshop/artifacts/{id}/handoff",
            post(super::workshop::transfers::handoff),
        )
        .route(
            "/api/v1/workshop/tasks/{id}/resume",
            post(super::workshop::checkpoints::publish),
        )
        .route(
            "/api/v1/workshop/knowledge",
            post(super::workshop::knowledge::search),
        )
        .merge(task_routes())
        .route("/api/v1/board/traces", get(board_traces))
        .route("/api/v1/presets/experience", get(preset_experience))
        .route("/api/v1/swarm/pool", get(swarm_pool))
        .route("/health", get(health))
        .route("/api/v1/snapshot", get(snapshot))
        .route(
            "/api/v1/diagnostics/capabilities",
            get(super::status::capabilities),
        )
        .route(
            "/api/v1/diagnostics/overview",
            get(super::diagnostics::overview),
        )
        .route(
            "/api/v1/diagnostics/backup",
            post(super::diagnostics::backup),
        )
        .route("/api/v1/agent-instances/{id}/messages", post(send_message))
        .route("/api/v1/messages", get(messages))
        .route("/api/v1/messages/{id}", get(message))
        .route("/api/v1/messages/{id}/actions", post(message_action))
        .route("/api/v1/presets", post(publish))
        .route("/api/v1/presets/{name}/{version}", delete(preset_delete))
        .route("/api/v1/ants", get(list_ants).post(hatch_ant))
        .route("/api/v1/ants/{id}/retire", post(retire_ant))
        .route("/api/v1/agent-fleets", get(fleets).post(spawn))
        .route("/api/v1/agent-fleets/{id}", get(fleet))
        .route("/api/v1/agent-fleets/{id}/actions", post(fleet_action))
        .route("/api/v1/operations/{id}", get(operation))
        .route("/api/v1/agent-instances/{id}/actions", post(transition))
        .route("/api/v1/agent-instances/{id}/session", get(session))
        .route("/api/v1/runs/{id}", get(run))
        .route("/api/v1/direct/runs", post(super::handlers::direct_run))
        .route("/api/v1/runs/{id}/cancel", post(cancel))
        .route(
            "/api/v1/runs/{id}/approval",
            post(super::handlers::run_approval),
        )
        .route("/api/v1/workspaces", get(workspace_catalog))
        .route("/api/v1/workspaces/changes", get(workspace_changes))
        .route(
            "/api/v1/workspaces/changes/{seq}/previous",
            get(workspace_previous),
        )
        .route(
            "/api/v1/agent-instances/{id}/workspace",
            get(workspace_files),
        )
        .route(
            "/api/v1/agent-instances/{id}/workspace/file",
            get(workspace_file),
        )
        .route("/api/v1/deliveries/work", get(completed_work))
        .route("/api/v1/deliveries/files", get(published_files))
        .route("/api/v1/workspace-artifacts", get(workspace_artifacts))
        .route("/api/v1/workspace-artifacts/{id}", get(workspace_artifact))
        .route("/api/v1/events", get(events))
        .route(
            "/api/v1/colony/environment/folders",
            get(super::colony_environment::folders).post(super::colony_environment::add),
        )
        .route(
            "/api/v1/colony/environment/folders/browse",
            post(super::colony_environment::browse),
        )
        .route(
            "/api/v1/colony/environment/folders/{id}",
            delete(super::colony_environment::remove),
        )
        .route(
            "/api/v1/colony/environment/folders/{id}/scan",
            post(super::colony_environment::rescan),
        )
        .route(
            "/api/v1/colony/environment/search",
            get(super::colony_environment::search),
        )
        .route(
            "/api/v1/memory/personal",
            get(super::colony_environment::memory_documents),
        )
        .route(
            "/api/v1/memory/personal/{id}",
            axum::routing::put(super::colony_environment::update_memory_document)
                .delete(super::colony_environment::delete_memory_document),
        )
        .route(
            "/api/v1/memory/colony",
            get(super::colony_environment::colony_memory_entries),
        )
        .route(
            "/api/v1/memory/colony/{id}",
            axum::routing::put(super::colony_environment::change_knowledge),
        )
        // Older clients still manage local evidence through the environment routes.
        .route(
            "/api/v1/colony/environment/knowledge",
            get(super::colony_environment::knowledge),
        )
        .route(
            "/api/v1/colony/environment/knowledge/{id}",
            axum::routing::put(super::colony_environment::change_knowledge),
        )
        .route(
            "/api/v1/colony/environment/memory",
            get(super::colony_environment::memory).put(super::colony_environment::save_memory),
        )
        .route(
            "/api/v1/colony/environment/memory/documents",
            get(super::colony_environment::memory_documents),
        )
        .route(
            "/api/v1/colony/environment/memory/documents/{id}",
            axum::routing::put(super::colony_environment::update_memory_document)
                .delete(super::colony_environment::delete_memory_document),
        )
        .route("/api/v1/settings/model-provider", post(save_provider))
        .route(
            "/api/v1/settings/model-services",
            get(model_services).post(save_model_service),
        )
        .route(
            "/api/v1/settings/model-services/discover",
            post(discover_service_models),
        )
        .route(
            "/api/v1/settings/model-services/catalog",
            post(discover_service_model_catalog),
        )
        .route(
            "/api/v1/settings/model-services/test",
            post(test_model_service),
        )
        .route(
            "/api/v1/settings/model-services/{id}",
            delete(delete_model_service)
                .post(default_model_service)
                .put(select_model_service),
        )
        .route("/api/v1/settings/catalog", get(settings_catalog))
        .route(
            "/api/v1/settings/acp-providers",
            get(super::client_inject::get_acp_providers)
                .put(super::client_inject::save_acp_providers),
        )
        .route(
            "/api/v1/settings/acp-providers/checks",
            get(super::client_inject::get_acp_provider_checks)
                .put(super::client_inject::save_acp_provider_checks),
        )
        .route(
            "/api/v1/memory/imported-sessions",
            get(super::client_inject::list_imported_sessions)
                .post(super::client_inject::import_sessions),
        )
        .route(
            "/api/v1/memory/imported-sessions/messages",
            get(super::client_inject::get_imported_session_messages),
        )
        .route(
            "/api/v1/settings/information-sources",
            get(information_sources).post(change_information_source),
        )
        .route("/api/v1/settings", get(settings).post(update_settings))
        .route("/api/v1/sharing/status", get(super::sharing::status))
        .route("/api/v1/sharing/start", post(super::sharing::start))
        .route("/api/v1/sharing/stop", post(super::sharing::stop))
        .route("/api/v1/sharing/access", get(super::sharing::list_access))
        .route(
            "/api/v1/sharing/invitations",
            post(super::sharing::create_invitation),
        )
        .route(
            "/api/v1/sharing/access/{id}",
            delete(super::sharing::revoke_access),
        )
        .route(
            "/api/v1/sharing/access/revoke-all",
            post(super::sharing::revoke_all),
        )
        .route(
            "/api/v1/plugins/ant3-core",
            get(core_plugin).put(set_core_plugin),
        )
        .route("/api/v1/plugins", get(super::plugins::list_plugins))
        .route(
            "/api/v1/plugins/{id}",
            axum::routing::put(super::plugins::set_plugin),
        )
        .route(
            "/api/v1/plugins/{id}/settings",
            get(super::plugins::get_plugin_settings),
        )
        .route(
            "/api/v1/plugins/{id}/settings/{section}",
            axum::routing::put(super::plugins::save_plugin_settings),
        )
        .route(
            "/api/v1/plugins/{id}/domains",
            get(super::plugin_domains::list_plugin_domains),
        )
        .route(
            "/api/v1/plugins/{id}/domains/{domain}/uninstall",
            post(super::plugin_domains::uninstall_plugin_domain),
        )
        .route(
            "/api/v1/plugins/{id}/actions/{action}",
            post(super::plugin_domains::invoke_plugin_action),
        )
        .route(
            "/api/v1/plugin-domains/{plugin}/{domain}/records",
            post(super::plugin_domains::create_plugin_domain_record),
        )
        .route(
            "/api/v1/plugin-domains/{plugin}/{domain}/records/query",
            post(super::plugin_domains::query_plugin_domain_records),
        )
        .route(
            "/api/v1/plugin-domains/{plugin}/{domain}/records/{id}",
            get(super::plugin_domains::get_plugin_domain_record)
                .put(super::plugin_domains::update_plugin_domain_record)
                .delete(super::plugin_domains::delete_plugin_domain_record),
        )
        .route(
            "/api/v1/plugin-domains/{plugin}/{domain}/views",
            post(super::plugin_domains::approve_plugin_domain_view),
        )
        .route(
            "/api/v1/plugin-domains/{plugin}/{domain}/views/{reader}/{view}",
            delete(super::plugin_domains::revoke_plugin_domain_view),
        )
        .route(
            "/api/v1/mcp/connections",
            get(super::plugins::mcp_connections).post(super::plugins::create_mcp_connection),
        )
        .route(
            "/api/v1/mcp/connections/test",
            post(super::plugins::test_mcp_connection),
        )
        .route(
            "/api/v1/mcp/connections/{id}",
            axum::routing::put(super::plugins::update_mcp_connection)
                .delete(super::plugins::delete_mcp_connection),
        )
        .route(
            "/api/v1/mcp/connections/{id}/test",
            post(super::plugins::test_saved_mcp_connection),
        )
        .layer(DefaultBodyLimit::max(crate::limits::HTTP_JSON_BYTES))
        .route(
            "/api/v1/board/tasks/with-attachments",
            post(board_create_with_attachments).layer(DefaultBodyLimit::max(
                ant3_platform::board::MAX_ATTACHMENT_BYTES
                    + crate::limits::TASK_MULTIPART_OVERHEAD_BYTES,
            )),
        )
        .route(
            "/api/v1/chat/workshop/with-attachments",
            post(super::chat::workshop_upload).layer(DefaultBodyLimit::max(
                ant3_platform::board::MAX_ATTACHMENT_BYTES
                    + crate::limits::TASK_MULTIPART_OVERHEAD_BYTES,
            )),
        )
        .layer(middleware::from_fn_with_state(
            app.clone(),
            super::workshop::route,
        ))
        .layer(middleware::from_fn_with_state(app.clone(), guard))
        .layer(middleware::from_fn(localize))
        .with_state(app)
}

async fn health(
    State(app): State<App>,
    shutdown: Option<axum::Extension<ant3_plugin_api::CancellationToken>>,
) -> Response {
    if shutdown.is_some_and(|token| token.is_cancelled()) {
        return fault(503, "worker_unavailable").into_response();
    }
    match app.store.storage_stats() {
        Ok(storage) => {
            let running_runs = storage["running_runs"].as_i64().unwrap_or(0);
            Json(json!({"status":"ok","product":"Ant³","stage":"kernel-preview","running_runs":running_runs,"storage":storage})).into_response()
        }
        Err(error) => (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({"status":"degraded","product":"Ant³","error":error.1})),
        )
            .into_response(),
    }
}

pub(super) fn task_routes() -> Router<App> {
    Router::new()
        .route("/api/v1/board/tasks", post(board_create))
        .route("/api/v1/board/tasks/{id}", get(board_show).delete(board_delete))
        .route(
            "/api/v1/board/tasks/{id}/complete-reminder",
            post(board_complete_reminder),
        )
        .route("/api/v1/board/tasks/{id}/cancel", post(board_cancel))
        .route("/api/v1/board/tasks/{id}/schedule", post(board_schedule_state))
        .route("/api/v1/board/tasks/{id}/review", post(board_review))
        .route(
            "/api/v1/board/tasks/{id}/interaction",
            get(task_execution_status).post(post_task_input),
        )
        .route(
            "/api/v1/board/tasks/{id}/ant-conversation",
            post(ant_conversation),
        )
        .route("/api/v1/board/tasks/{id}/follow-up", post(queue_followup))
        .route("/api/v1/board/tasks/{id}/approval", post(decide_approval))
        .route("/api/v1/board/tasks/{id}/control", post(control_task_run))
        .route("/api/v1/board/tasks/{id}/energy", get(board_energy))
}
