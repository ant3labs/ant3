use super::auth::{guard, login, logout};
use super::handlers::*;
use super::*;
// 固定路径路由：未知的页面路径一律交回前端入口，API 与静态资源仍然 404。
async fn spa_fallback(uri: Uri) -> Response {
    let asset = uri
        .path()
        .rsplit('/')
        .next()
        .is_some_and(|last| last.contains('.'));
    if uri.path().starts_with("/api/") || asset {
        return StatusCode::NOT_FOUND.into_response();
    }
    Html(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../web/index.html"
    )))
    .into_response()
}
pub fn router(app: App) -> Router {
    Router::new()
        .route(
            "/api/v1/chat/messages",
            get(super::chat::messages).post(super::chat::post_message),
        )
        .route("/api/chat/stream", get(super::chat::stream))
        .route("/api/chat/history", get(super::chat::history))
        .route(
            "/chat.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
                    include_str!(concat!(
                        env!("CARGO_MANIFEST_DIR"),
                        "/../../web/src/features/chat/chat.js"
                    )),
                )
            }),
        )
        .route(
            "/chat.css",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/css; charset=utf-8")],
                    include_str!(concat!(
                        env!("CARGO_MANIFEST_DIR"),
                        "/../../web/src/features/chat/chat.css"
                    )),
                )
            }),
        )
        .route(
            "/board.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
                    include_str!(concat!(
                        env!("CARGO_MANIFEST_DIR"),
                        "/../../web/src/features/board/board.js"
                    )),
                )
            }),
        )
        .route(
            "/colony.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
                    include_str!(concat!(
                        env!("CARGO_MANIFEST_DIR"),
                        "/../../web/src/features/colony/colony.js"
                    )),
                )
            }),
        )
        .route(
            "/inbox.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
                    include_str!(concat!(
                        env!("CARGO_MANIFEST_DIR"),
                        "/../../web/src/features/inbox/inbox.js"
                    )),
                )
            }),
        )
        .route(
            "/researcher.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
                    include_str!(concat!(
                        env!("CARGO_MANIFEST_DIR"),
                        "/../../web/src/features/researcher/researcher.js"
                    )),
                )
            }),
        )
        .route("/api/board", get(board_list))
        .route("/api/board/tasks", post(board_create))
        .route("/api/board/tasks/{id}", get(board_show))
        .route("/api/board/tasks/{id}/cancel", post(board_cancel))
        .route("/api/board/tasks/{id}/review", post(board_review))
        .route("/api/board/tasks/{id}/audits", get(board_audits))
        .route("/api/board/tasks/{id}/energy", get(board_energy).post(board_top_up))
        .route("/api/board/tasks/{id}/notes", get(board_notes))
        .route("/api/board/traces", get(board_traces))
        .route("/api/presets/experience", get(preset_experience))
        .route("/api/swarm/pool", get(swarm_pool))
        .route(
            "/api/v1/presets/{name}/{version}/configuration",
            axum::routing::put(preset_configuration),
        )
        .route("/api/v1/board", get(board_list))
        .route("/api/v1/board/tasks", post(board_create))
        .route("/api/v1/board/tasks/{id}", get(board_show))
        .route("/api/v1/board/tasks/{id}/cancel", post(board_cancel))
        .route("/api/v1/board/tasks/{id}/review", post(board_review))
        .route("/api/v1/board/tasks/{id}/interaction", get(task_execution_status).post(post_task_input))
        .route("/api/v1/board/tasks/{id}/control", post(control_task_run))
        .route("/api/v1/board/tasks/{id}/audits", get(board_audits))
        .route("/api/v1/board/tasks/{id}/energy", get(board_energy).post(board_top_up))
        .route("/api/v1/board/tasks/{id}/notes", get(board_notes))
        .route("/api/v1/board/traces", get(board_traces))
        .route("/api/v1/presets/experience", get(preset_experience))
        .route("/api/v1/swarm/pool", get(swarm_pool))
        .route(
            "/studio.css",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/css; charset=utf-8")],
                    include_str!(concat!(
                        env!("CARGO_MANIFEST_DIR"),
                        "/../../web/src/features/studio/studio.css"
                    )),
                )
            }),
        )
        .route(
            "/studio.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
                    include_str!(concat!(
                        env!("CARGO_MANIFEST_DIR"),
                        "/../../web/src/features/studio/studio.js"
                    )),
                )
            }),
        )
        .route(
            "/",
            get(|| async {
                Html(include_str!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/../../web/index.html"
                )))
            }),
        )
        .route(
            "/app.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
                    include_str!(concat!(
                        env!("CARGO_MANIFEST_DIR"),
                        "/../../web/src/app/app.js"
                    )),
                )
            }),
        )
        .route(
            "/app.css",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/css; charset=utf-8")],
                    include_str!(concat!(
                        env!("CARGO_MANIFEST_DIR"),
                        "/../../web/src/app/app.css"
                    )),
                )
            }),
        )
        .route(
            "/presets.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
                    include_str!(concat!(
                        env!("CARGO_MANIFEST_DIR"),
                        "/../../web/src/features/presets/presets.js"
                    )),
                )
            }),
        )
        .route(
            "/plugins.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
                    include_str!(concat!(
                        env!("CARGO_MANIFEST_DIR"),
                        "/../../web/src/features/plugins/plugins.js"
                    )),
                )
            }),
        )
        .route(
            "/fleets.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
                    include_str!(concat!(
                        env!("CARGO_MANIFEST_DIR"),
                        "/../../web/src/features/agents/fleets.js"
                    )),
                )
            }),
        )
        .route(
            "/mark.svg",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "image/svg+xml")],
                    include_str!(concat!(
                        env!("CARGO_MANIFEST_DIR"),
                        "/../../docs/brand/mark.svg"
                    )),
                )
            }),
        )
        .route(
            "/health",
            get(|| async {
                Json(json!({"status":"ok","product":"Ant³","stage":"kernel-preview"}))
            }),
        )
        .route("/api/login", post(login))
        .route("/api/logout", post(logout))
        .route("/api/v1/snapshot", get(snapshot))
        .route(
            "/messages.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
                    include_str!(concat!(
                        env!("CARGO_MANIFEST_DIR"),
                        "/../../web/src/features/messages/messages.js"
                    )),
                )
            }),
        )
        .route("/api/v1/agent-instances/{id}/messages", post(send_message))
        .route("/api/v1/messages", get(messages))
        .route("/api/v1/messages/{id}", get(message))
        .route("/api/v1/messages/{id}/actions", post(message_action))
        .route("/api/v1/presets", post(publish))
        .route("/api/v1/presets/{name}/{version}", delete(preset_delete))
        .route("/api/v1/plugins", post(install))
        .route(
            "/api/v1/process-plugins",
            get(process_plugins).post(install_process),
        )
        .route(
            "/api/v1/process-plugins/{id}/{version}",
            get(process_plugin),
        )
        .route(
            "/api/v1/process-plugins/{id}/{version}/actions",
            post(process_plugin_action),
        )
        .route("/api/v1/agent-fleets", get(fleets).post(spawn))
        .route("/api/v1/agent-fleets/{id}", get(fleet))
        .route("/api/v1/agent-fleets/{id}/actions", post(fleet_action))
        .route("/api/v1/operations/{id}", get(operation))
        .route("/api/v1/agent-instances/{id}/actions", post(transition))
        .route("/api/v1/agent-instances/{id}/session", get(session))
        .route("/api/v1/runs/{id}", get(run))
        .route("/api/v1/runs/{id}/cancel", post(cancel))
        .route("/api/v1/workspaces", get(workspace_catalog))
        .route(
            "/api/v1/agent-instances/{id}/workspace",
            get(workspace_files),
        )
        .route(
            "/api/v1/agent-instances/{id}/workspace/file",
            get(workspace_file),
        )
        .route("/api/v1/workspace-artifacts", get(workspace_artifacts))
        .route("/api/v1/workspace-artifacts/{id}", get(workspace_artifact))
        .route(
            "/workspaces.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
                    include_str!(concat!(
                        env!("CARGO_MANIFEST_DIR"),
                        "/../../web/src/features/workspaces/workspaces.js"
                    )),
                )
            }),
        )
        .route("/api/v1/events", get(events))
        .route(
            "/api/v1/colony/environment/folders",
            get(super::colony_environment::folders).post(super::colony_environment::add),
        )
        .route(
            "/api/v1/colony/environment/folders/{id}",
            delete(super::colony_environment::remove),
        )
        .route(
            "/api/v1/colony/environment/folders/{id}/scan",
            post(super::colony_environment::rescan),
        )
        .route("/api/v1/colony/environment/search", get(super::colony_environment::search))
        .route("/api/v1/colony/environment/memory",
            get(super::colony_environment::memory).put(super::colony_environment::save_memory))
        .route("/api/v1/colony/environment/memory/documents",
            get(super::colony_environment::memory_documents))
        .route("/api/v1/colony/environment/memory/documents/{id}",
            axum::routing::put(super::colony_environment::update_memory_document)
                .delete(super::colony_environment::delete_memory_document))
        .route("/api/v1/settings/model-provider", post(save_provider))
        .route("/api/v1/settings/model-services", get(model_services).post(save_model_service))
        .route("/api/v1/settings/model-services/discover", post(discover_service_models))
        .route("/api/v1/settings/model-services/test", post(test_model_service))
        .route("/api/v1/settings/model-services/{id}", delete(delete_model_service).post(default_model_service))
        .route("/api/v1/settings", get(settings).post(update_settings))
        .fallback(spa_fallback)
        .layer(DefaultBodyLimit::max(ant3_domain::limits::HTTP_JSON_BYTES))
        .route(
            "/api/v1/board/tasks/with-attachments",
            post(board_create_with_attachments).layer(DefaultBodyLimit::max(
                ant3_platform::board::MAX_ATTACHMENT_BYTES + ant3_domain::limits::TASK_MULTIPART_OVERHEAD_BYTES,
            )),
        )
        .layer(middleware::from_fn_with_state(app.clone(), guard))
        .with_state(app)
}
