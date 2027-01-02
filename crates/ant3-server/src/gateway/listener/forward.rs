use super::{GatewayState, LargeBoard, authorized, session_token, wait_until_stopped};
use crate::link::{PREFIX, WORKER_ID_HEADER, WORKER_PATH, WORKER_PERMISSION};
use axum::{
    body::{Body, to_bytes},
    extract::{OriginalUri, State},
    http::{HeaderMap, Method, StatusCode, header},
    response::{IntoResponse, Response},
};
use std::time::Duration;
use tokio::sync::watch;

fn shared_route(path: &str) -> bool {
    matches!(
        path,
        "/api/v1/board"
            | "/api/v1/swarm/pool"
            | "/api/v1/chat/messages"
            | "/api/chat/history"
            | "/api/chat/stream"
            | "/api/v1/workspace-artifacts"
            | "/api/v1/deliveries/work"
            | "/api/v1/deliveries/files"
    ) || path
        .strip_prefix("/api/v1/chat/workshop/attachments/")
        .is_some_and(|seq| seq.parse::<i64>().is_ok())
    || ["/api/v1/board/tasks/", "/api/v1/workspace-artifacts/"]
        .iter()
        .any(|prefix| {
            path.strip_prefix(prefix).is_some_and(|id| {
                !id.is_empty()
                    && id
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
            })
        })
}

fn settings_route(method: &Method, path: &str) -> bool {
    fn segment(value: &str) -> bool {
        !matches!(value, "" | "." | "..")
            && value
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"_.-".contains(&byte))
    }

    let parts: Vec<_> = path.split('/').collect();
    match (method, parts.as_slice()) {
        (&Method::GET | &Method::HEAD | &Method::POST, ["", "api", "v1", "ants"])
        | (&Method::GET | &Method::HEAD, ["", "api", "v1", "settings"])
        | (&Method::GET | &Method::HEAD, ["", "api", "v1", "settings", "catalog"])
        | (&Method::POST, ["", "api", "v1", "settings" | "presets"])
        | (
            &Method::GET | &Method::HEAD | &Method::POST,
            ["", "api", "v1", "settings", "model-services"],
        )
        | (
            &Method::GET | &Method::HEAD | &Method::POST,
            ["", "api", "v1", "colony", "environment", "folders"],
        )
        | (
            &Method::POST,
            [
                "",
                "api",
                "v1",
                "colony",
                "environment",
                "folders",
                "browse",
            ],
        )
        | (&Method::GET | &Method::HEAD, ["", "api", "v1", "memory", "personal" | "colony"])
        | (&Method::GET | &Method::HEAD, ["", "api", "v1", "colony", "environment", "knowledge"])
        | (
            &Method::GET | &Method::HEAD,
            [
                "",
                "api",
                "v1",
                "colony",
                "environment",
                "memory",
                "documents",
            ],
        ) => true,
        (
            &Method::POST | &Method::PUT | &Method::DELETE,
            ["", "api", "v1", "settings", "model-services", id],
        )
        | (&Method::POST, ["", "api", "v1", "ants", id, "retire"])
        | (&Method::DELETE, ["", "api", "v1", "colony", "environment", "folders", id])
        | (
            &Method::POST,
            [
                "",
                "api",
                "v1",
                "colony",
                "environment",
                "folders",
                id,
                "scan",
            ],
        )
        | (&Method::PUT, ["", "api", "v1", "memory", "colony", id])
        | (&Method::PUT | &Method::DELETE, ["", "api", "v1", "memory", "personal", id])
        | (&Method::PUT, ["", "api", "v1", "colony", "environment", "knowledge", id])
        | (
            &Method::PUT | &Method::DELETE,
            [
                "",
                "api",
                "v1",
                "colony",
                "environment",
                "memory",
                "documents",
                id,
            ],
        ) => segment(id),
        (&Method::DELETE, ["", "api", "v1", "presets", name, version])
        | (
            &Method::PUT | &Method::PATCH,
            ["", "api", "v1", "presets", name, version, "configuration"],
        ) => segment(name) && segment(version),
        _ => false,
    }
}

pub(super) async fn forward(
    State(gateway): State<GatewayState>,
    axum::Extension(stop): axum::Extension<watch::Receiver<bool>>,
    OriginalUri(uri): OriginalUri,
    method: Method,
    headers: HeaderMap,
    body: Body,
) -> Response {
    if *stop.borrow() {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    let Some(path) = uri.path().strip_prefix(PREFIX) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let Some(token) = session_token(&headers) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    let Some((client_id, permissions)) = authorized(&gateway, token.clone(), Some(&headers)).await
    else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    let worker = permissions == WORKER_PERMISSION;
    let worker_request = method == Method::POST && path == WORKER_PATH;
    if worker != worker_request {
        return StatusCode::FORBIDDEN.into_response();
    }
    if headers
        .get("x-ant3-host")
        .is_some_and(|id| id.as_bytes() != gateway.access.host_id().as_bytes())
    {
        return StatusCode::MISDIRECTED_REQUEST.into_response();
    }
    let attachments = method == Method::POST
        && matches!(
            path,
            "/api/v1/board/tasks/with-attachments" | "/api/v1/chat/workshop/with-attachments"
        );
    let allowed = match method {
        Method::GET | Method::HEAD => {
            shared_route(path)
                || path.strip_suffix("/interaction").is_some_and(|base| {
                    base.starts_with("/api/v1/board/tasks/") && shared_route(base)
                })
        }
        Method::POST => {
            attachments
                || matches!(path, "/api/v1/chat/workshop" | "/api/v1/chat/workshop/confirm")
                || path.strip_prefix("/api/v1/chat/workshop/runs/")
                    .and_then(|rest| rest.strip_suffix("/cancel"))
                    .is_some_and(|run| run.len() == 32 && run.bytes().all(|b| b.is_ascii_hexdigit()))
                || path == "/api/v1/board/tasks"
                || [
                    "/review",
                    "/complete-reminder",
                    "/schedule",
                    "/cancel",
                    "/interaction",
                    "/control",
                    "/follow-up",
                    "/ant-conversation",
                    "/approval",
                ]
                .into_iter()
                .any(|suffix| {
                    path.strip_suffix(suffix).is_some_and(|base| {
                        base.starts_with("/api/v1/board/tasks/") && shared_route(base)
                    })
                })
        }
        _ => false,
    };
    if !worker_request && !allowed && !settings_route(&method, path) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let url = uri
        .path_and_query()
        .and_then(|value| value.as_str().strip_prefix(PREFIX))
        .unwrap_or(path);
    let post_body = if attachments {
        let Some(content_type) = headers
            .get(header::CONTENT_TYPE)
            .filter(|value| value.as_bytes().starts_with(b"multipart/form-data;"))
        else {
            return StatusCode::UNSUPPORTED_MEDIA_TYPE.into_response();
        };
        Some((
            content_type.clone(),
            reqwest::Body::wrap_stream(body.into_data_stream()),
        ))
    } else if matches!(method, Method::POST | Method::PUT | Method::PATCH) {
        match to_bytes(body, crate::limits::HTTP_JSON_BYTES).await {
            Ok(bytes) => Some(("application/json".parse().unwrap(), bytes.into())),
            Err(_) => return StatusCode::PAYLOAD_TOO_LARGE.into_response(),
        }
    } else {
        None
    };
    let response = async {
        let mut request = gateway
            .http
            .request(method.clone(), format!("{}{url}", gateway.upstream))
            .bearer_auth(&gateway.upstream_token);
        if worker_request {
            request = request.header(WORKER_ID_HEADER, client_id);
        }
        for language in headers.get_all(header::ACCEPT_LANGUAGE) {
            request = request.header(header::ACCEPT_LANGUAGE, language);
        }
        if let Some(id) = headers.get("last-event-id") {
            request = request.header("last-event-id", id);
        }
        if let Some((content_type, body)) = post_body {
            request = request
                .header(header::CONTENT_TYPE, content_type)
                .body(body);
            if let Some(id) = headers.get("idempotency-key") {
                request = request.header("idempotency-key", id);
            }
        }
        request.send().await
    }
    .await;
    let Ok(response) = response else {
        return StatusCode::BAD_GATEWAY.into_response();
    };
    let status = response.status();
    let large_board = path == "/api/v1/board"
        && method == Method::GET
        && status == StatusCode::OK
        && response.content_length().is_none_or(|size| size >= 1024);
    let content_type = response.headers().get(header::CONTENT_TYPE).cloned();
    let language = response.headers().get(header::CONTENT_LANGUAGE).cloned();
    let body = if path == "/api/chat/stream" {
        use futures_util::StreamExt as _;
        let revoke = async move {
            loop {
                tokio::select! {
                    _ = wait_until_stopped(stop.clone()) => break,
                    _ = tokio::time::sleep(Duration::from_secs(2)) => {
                        if authorized(&gateway, token.clone(), None).await.is_none() {
                            break;
                        }
                    }
                }
            }
        };
        Body::from_stream(response.bytes_stream().take_until(revoke))
    } else {
        Body::from_stream(response.bytes_stream())
    };
    let mut response = Response::new(body);
    *response.status_mut() = status;
    if large_board {
        response.extensions_mut().insert(LargeBoard);
    }
    let headers = response.headers_mut();
    headers.insert(header::CACHE_CONTROL, "no-store".parse().unwrap());
    if let Some(content_type) = content_type {
        headers.insert(header::CONTENT_TYPE, content_type);
    }
    if let Some(language) = language {
        headers.insert(header::CONTENT_LANGUAGE, language);
        headers.insert(
            header::VARY,
            header::HeaderValue::from_static("Accept-Language"),
        );
    }
    response
}
