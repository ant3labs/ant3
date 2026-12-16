use crate::discovery::{MAX_DISCOVERED, Proof, ProofRequest, challenge, to_hex};
use crate::{AccessStore, Identity, PREFIX, PairRequest, store::LEGACY_FULL_ACCESS, valid_secret};
use crate::{Route, RouteCatalog, WORKER_ID_HEADER, WORKER_PATH, WORKER_PERMISSION};
use anyhow::{Context, Result, ensure};
use axum::{
    Json, Router,
    body::{Body, to_bytes},
    extract::{DefaultBodyLimit, OriginalUri, Query, State},
    http::{HeaderMap, Method, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use reqwest::{Client, redirect::Policy};
use ring::signature::{Ed25519KeyPair, KeyPair as _};
use std::{
    net::{Ipv4Addr, SocketAddr, TcpListener},
    sync::{Arc, RwLock},
    time::Duration,
};
use tokio::{runtime::Handle, sync::watch, task::JoinHandle};

pub struct Gateway {
    router: Router,
    runtime: Handle,
    listeners: Vec<Listener>,
    discovery: Arc<RwLock<Vec<String>>>,
    advertised: Vec<String>,
    addresses: Vec<SocketAddr>,
}

struct Listener {
    address: SocketAddr,
    stop: watch::Sender<bool>,
    task: JoinHandle<()>,
}

#[derive(Clone, Copy)]
struct LargeBoard;

fn compress_board(
    _: StatusCode,
    _: axum::http::Version,
    _: &HeaderMap,
    extensions: &axum::http::Extensions,
) -> bool {
    extensions.get::<LargeBoard>().is_some()
}

#[derive(Clone)]
struct GatewayState {
    access: AccessStore,
    upstream: String,
    upstream_token: String,
    discovery: Arc<RwLock<Vec<String>>>,
    signer: Arc<Ed25519KeyPair>,
    http: Client,
}

// A client-generated nonce correlates local diagnostic logs without recording addresses or credentials.
async fn trace_mobile_read(
    request: axum::extract::Request,
    next: axum::middleware::Next,
) -> Response {
    let Some(id) = request.headers().get("x-ant3-probe").filter(|value| {
        request.method() == Method::GET
            && value.as_bytes().len() == 8
            && value.as_bytes().iter().all(u8::is_ascii_hexdigit)
    }).cloned() else {
        return next.run(request).await;
    };
    let started = std::time::Instant::now();
    let label = id.to_str().expect("ASCII probe ID");
    probe_log(&format!("id={label} received"));
    let mut response = next.run(request).await;
    let ms = started.elapsed().as_millis() as u64;
    probe_log(&format!("id={label} status={} headersMs={ms}", response.status().as_u16()));
    response.headers_mut().insert("x-ant3-probe", id);
    response.headers_mut().insert("x-ant3-gateway-ms", ms.into());
    response
}

fn probe_log(message: &str) {
    #[cfg(target_os = "macos")]
    {
        let text = std::ffi::CString::new(message).expect("fixed diagnostic fields");
        // SAFETY: constant format and one valid NUL-terminated string for the duration of the call.
        unsafe { libc::syslog(libc::LOG_NOTICE, c"Ant3 connection %s".as_ptr(), text.as_ptr()) };
    }
    #[cfg(not(target_os = "macos"))]
    eprintln!("Ant3 connection {message}");
}

impl Gateway {
    /// All listeners serve the same access store and a single local upstream.
    pub fn start(
        addresses: &[SocketAddr],
        upstream_port: u16,
        upstream_token: String,
        access: AccessStore,
        runtime: &Handle,
    ) -> Result<Self> {
        ensure!(
            upstream_port != 0 && valid_secret(&upstream_token),
            "invalid local upstream"
        );
        let http = Client::builder()
            .connect_timeout(Duration::from_secs(crate::limits::SHARED_CONNECT_SECONDS))
            .read_timeout(Duration::from_secs(crate::limits::SHARED_READ_SECONDS))
            .redirect(Policy::none())
            .no_proxy()
            .build()?;
        let discovery = Arc::new(RwLock::new(Vec::new()));
        let signer = Arc::new(access.route_signer()?);
        let state = GatewayState {
            discovery: discovery.clone(),
            signer,
            upstream: format!("http://{}:{upstream_port}", Ipv4Addr::LOCALHOST),
            upstream_token,
            access,
            http,
        };
        let router = Router::new()
            .route("/ant3-share/identity", get(identity))
            .route("/ant3-share/routes", get(route_catalog))
            .route("/ant3-share/route-proof", get(route_proof))
            .route("/ant3-share/pair", post(exchange))
            .route("/ant3-share/api/{*path}", get(forward).post(forward).put(forward).patch(forward).delete(forward))
            .route("/ant3-share/session", get(session).delete(disconnect))
            .layer(tower_http::compression::CompressionLayer::new().compress_when(compress_board))
            .layer(axum::middleware::from_fn(trace_mobile_read))
            .layer(DefaultBodyLimit::max(crate::limits::SHARED_JSON_BYTES))
            .with_state(state);
        let mut gateway = Self {
            router,
            runtime: runtime.clone(),
            listeners: Vec::new(),
            addresses: Vec::new(),
            discovery,
            advertised: Vec::new(),
        };
        gateway.rebind(addresses)?;
        Ok(gateway)
    }

    pub fn rebind(&mut self, addresses: &[SocketAddr]) -> Result<()> {
        self.rebind_listeners(addresses, false)
    }

    /// Reconcile addresses discovered from the OS. Keep serving reachable interfaces
    /// even if a different interface disappeared between discovery and bind.
    pub fn refresh_listeners(&mut self, addresses: &[SocketAddr]) -> Result<()> {
        self.rebind_listeners(addresses, true)
    }

    fn rebind_listeners(&mut self, addresses: &[SocketAddr], allow_partial: bool) -> Result<()> {
        ensure!(
            !addresses.is_empty() && addresses.len() <= MAX_DISCOVERED + 1,
            "invalid number of sharing listeners"
        );
        ensure!(
            addresses
                .iter()
                .all(|address| crate::routes::private_ip(address.ip())),
            "sharing must bind to a loopback or private IP"
        );
        let mut failures = Vec::new();
        let mut additions = Vec::new();
        {
            let _runtime = self.runtime.enter();
            for address in addresses {
                if self
                    .listeners
                    .iter()
                    .any(|listener| listener.address == *address && !listener.task.is_finished())
                {
                    continue;
                }
                let bind = || -> Result<tokio::net::TcpListener> {
                    let socket = TcpListener::bind(address)
                        .with_context(|| format!("cannot bind sharing at {address}"))?;
                    socket.set_nonblocking(true)?;
                    Ok(tokio::net::TcpListener::from_std(socket)?)
                };
                match bind() {
                    Ok(socket) => additions.push(socket),
                    Err(error) if allow_partial => failures.push(error.to_string()),
                    Err(error) => return Err(error),
                }
            }
        }
        self.listeners.retain(|listener| {
            addresses.contains(&listener.address) && !listener.task.is_finished()
        });
        for socket in additions {
            let address = socket.local_addr()?;
            let (stop, stopped) = watch::channel(false);
            let router = self.router.clone().layer(axum::Extension(stopped.clone()));
            let task = self.runtime.spawn(async move {
                if let Err(error) = axum::serve(socket, router)
                    .with_graceful_shutdown(wait_until_stopped(stopped))
                    .await
                {
                    eprintln!("Ant³ sharing listener stopped: {error}");
                }
            });
            self.listeners.push(Listener {
                address,
                stop,
                task,
            });
        }
        self.addresses = self
            .listeners
            .iter()
            .map(|listener| listener.address)
            .collect();
        self.update_catalog();
        ensure!(failures.is_empty(), "{}", failures.join("; "));
        Ok(())
    }

    pub fn set_advertised_routes(
        &mut self,
        origins: impl IntoIterator<Item = impl AsRef<str>>,
    ) -> Result<()> {
        self.advertised = Self::advertised_routes(origins)?;
        self.update_catalog();
        Ok(())
    }

    pub(crate) fn rebind_with_advertised_routes(
        &mut self,
        addresses: &[SocketAddr],
        origins: impl IntoIterator<Item = impl AsRef<str>>,
    ) -> Result<()> {
        let routes = Self::advertised_routes(origins)?;
        self.rebind(addresses)?;
        self.advertised = routes;
        self.update_catalog();
        Ok(())
    }

    fn advertised_routes(origins: impl IntoIterator<Item = impl AsRef<str>>) -> Result<Vec<String>> {
        let mut routes = Vec::new();
        for origin in origins {
            let route = Route::new(origin.as_ref())?.endpoint;
            if routes.contains(&route) {
                continue;
            }
            ensure!(
                routes.len() < MAX_DISCOVERED,
                "too many advertised sharing paths"
            );
            routes.push(route);
        }
        Ok(routes)
    }

    fn update_catalog(&self) {
        let mut routes: Vec<_> = self
            .addresses
            .iter()
            .filter(|address| !address.ip().is_loopback())
            .map(|address| format!("http://{address}"))
            .collect();
        for origin in &self.advertised {
            if !routes.contains(origin) {
                routes.push(origin.clone());
            }
        }
        routes.truncate(MAX_DISCOVERED);
        *self
            .discovery
            .write()
            .unwrap_or_else(|error| error.into_inner()) = routes;
    }

    pub fn addresses(&self) -> &[SocketAddr] {
        &self.addresses
    }

    pub fn listens_on(&self, addresses: &[SocketAddr]) -> bool {
        self.listeners.len() == addresses.len()
            && self.listeners.iter().all(|listener| {
                addresses.contains(&listener.address) && !listener.task.is_finished()
            })
    }

    pub fn running(&self) -> bool {
        self.listeners
            .iter()
            .any(|listener| !listener.task.is_finished())
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        let _ = self.stop.send(true);
    }
}

async fn wait_until_stopped(mut stop: watch::Receiver<bool>) {
    let _ = stop.wait_for(|stopped| *stopped).await;
}

async fn identity(State(gateway): State<GatewayState>) -> impl IntoResponse {
    (
        [(header::CACHE_CONTROL, "no-store")],
        Json(Identity {
            host_id: gateway.access.host_id().into(),
        }),
    )
}

async fn route_catalog(State(gateway): State<GatewayState>, headers: HeaderMap) -> Response {
    let Some(token) = session_token(&headers) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    if authorized(&gateway, token, None).await.is_none() {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    ([(header::CACHE_CONTROL, "no-store")], Json(current_catalog(&gateway))).into_response()
}

fn current_catalog(gateway: &GatewayState) -> RouteCatalog {
    let routes = gateway
        .discovery
        .read()
        .unwrap_or_else(|error| error.into_inner())
        .clone();
    RouteCatalog {
        host_id: gateway.access.host_id().into(),
        public_key: to_hex(gateway.signer.public_key().as_ref()),
        routes,
    }
}

async fn route_proof(
    State(gateway): State<GatewayState>,
    Query(request): Query<ProofRequest>,
) -> Response {
    if !valid_secret(&request.nonce) {
        return StatusCode::BAD_REQUEST.into_response();
    }
    let signature = gateway.signer.sign(challenge(&request.nonce).as_bytes());
    (
        [(header::CACHE_CONTROL, "no-store")],
        Json(Proof {
            signature: to_hex(signature.as_ref()),
        }),
    )
        .into_response()
}

async fn exchange(
    State(gateway): State<GatewayState>,
    axum::Extension(stop): axum::Extension<watch::Receiver<bool>>,
    Json(input): Json<PairRequest>,
) -> Response {
    if *stop.borrow() {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    let access = gateway.access.clone();
    match tokio::task::spawn_blocking(move || access.redeem(input)).await {
        Ok(Ok(Some(mut pairing))) => {
            pairing.route_catalog = Some(current_catalog(&gateway));
            ([(header::CACHE_CONTROL, "no-store")], Json(pairing)).into_response()
        }
        Ok(Ok(None)) => StatusCode::UNAUTHORIZED.into_response(),
        _ => StatusCode::SERVICE_UNAVAILABLE.into_response(),
    }
}

fn session_token(headers: &HeaderMap) -> Option<String> {
    let token = headers
        .get(header::AUTHORIZATION)?
        .to_str()
        .ok()?
        .strip_prefix("Bearer ")?;
    valid_secret(token).then(|| token.to_owned())
}

async fn authorized(gateway: &GatewayState, token: String, activity: Option<&HeaderMap>) -> Option<(String, u8)> {
    let access = gateway.access.clone();
    let record_activity = activity.is_some();
    let device_type = activity.and_then(|headers| headers.get(crate::DEVICE_TYPE_HEADER)).cloned();
    tokio::task::spawn_blocking(move || {
        access.authorize(&token, record_activity, device_type.as_ref().and_then(|v| v.to_str().ok()))
    })
        .await
        .ok()?.ok()?
}

async fn session(State(gateway): State<GatewayState>, headers: HeaderMap) -> Response {
    let Some(token) = session_token(&headers) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    if let Some((_, permissions)) = authorized(&gateway, token, Some(&headers)).await {
        (
            [(header::CACHE_CONTROL, "no-store")],
            Json(if permissions == WORKER_PERMISSION { permissions } else { LEGACY_FULL_ACCESS }),
        )
            .into_response()
    } else {
        StatusCode::UNAUTHORIZED.into_response()
    }
}

async fn disconnect(State(gateway): State<GatewayState>, headers: HeaderMap) -> Response {
    let Some(token) = session_token(&headers) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    match tokio::task::spawn_blocking(move || gateway.access.disconnect(&token)).await {
        Ok(Ok(())) => StatusCode::NO_CONTENT.into_response(),
        _ => StatusCode::SERVICE_UNAVAILABLE.into_response(),
    }
}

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
    ) || ["/api/v1/board/tasks/", "/api/v1/workspace-artifacts/"]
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
            && value.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"_.-".contains(&byte))
    }

    let parts: Vec<_> = path.split('/').collect();
    match (method, parts.as_slice()) {
        (&Method::GET | &Method::HEAD, ["", "api", "v1", "settings"])
        | (&Method::GET | &Method::HEAD, ["", "api", "v1", "settings", "catalog"])
        | (&Method::POST, ["", "api", "v1", "settings" | "presets"])
        | (&Method::GET | &Method::HEAD | &Method::POST, ["", "api", "v1", "settings", "model-services"])
        | (&Method::GET | &Method::HEAD | &Method::POST, ["", "api", "v1", "colony", "environment", "folders"])
        | (&Method::POST, ["", "api", "v1", "colony", "environment", "folders", "browse"])
        | (&Method::GET | &Method::HEAD, ["", "api", "v1", "memory", "personal" | "colony"])
        | (&Method::GET | &Method::HEAD, ["", "api", "v1", "colony", "environment", "knowledge"])
        | (&Method::GET | &Method::HEAD, ["", "api", "v1", "colony", "environment", "memory", "documents"]) => true,
        (&Method::POST | &Method::DELETE, ["", "api", "v1", "settings", "model-services", id])
        | (&Method::DELETE, ["", "api", "v1", "colony", "environment", "folders", id])
        | (&Method::POST, ["", "api", "v1", "colony", "environment", "folders", id, "scan"])
        | (&Method::PUT, ["", "api", "v1", "memory", "colony", id])
        | (&Method::PUT | &Method::DELETE, ["", "api", "v1", "memory", "personal", id])
        | (&Method::PUT, ["", "api", "v1", "colony", "environment", "knowledge", id])
        | (&Method::PUT | &Method::DELETE, ["", "api", "v1", "colony", "environment", "memory", "documents", id]) => segment(id),
        (&Method::DELETE, ["", "api", "v1", "presets", name, version])
        | (&Method::PUT | &Method::PATCH, ["", "api", "v1", "presets", name, version, "configuration"]) => segment(name) && segment(version),
        _ => false,
    }
}

async fn forward(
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
    let Some((client_id, permissions)) = authorized(&gateway, token.clone(), Some(&headers)).await else {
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
    let attachments = method == Method::POST && path == "/api/v1/board/tasks/with-attachments";
    let allowed = match method {
        Method::GET | Method::HEAD => {
            shared_route(path)
                || path.strip_suffix("/interaction").is_some_and(|base| {
                    base.starts_with("/api/v1/board/tasks/") && shared_route(base)
                })
        }
        Method::POST => {
            attachments
                || path == "/api/v1/board/tasks"
                || ["/review", "/complete-reminder", "/cancel", "/interaction", "/control", "/follow-up", "/approval"]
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
        match to_bytes(body, crate::limits::SHARED_JSON_BYTES).await {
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
        headers.insert(header::VARY, header::HeaderValue::from_static("Accept-Language"));
    }
    response
}
