//! A trusted personal workshop. Only the device accepting a task schedules it.
//! Mirrors are projections; never insert another scheduler's work into board_tasks.
use super::*;
mod deliveries;
pub(super) use deliveries::Library;
pub(super) mod checkpoints;
mod dispatch;
pub(super) mod knowledge;
pub(super) mod participation;
mod relay;
pub(super) mod transfers;
use crate::{ServerResult, remote_worker};
use ant3_storage::now;
use axum::{Extension, body::Body, extract::ConnectInfo, http::Method};
use serde::Serialize;
use std::{
    net::{IpAddr, SocketAddr},
    sync::{Arc, RwLock},
    time::Duration,
};
use uuid::Uuid;

#[derive(Deserialize)]
struct Config {
    workshop: String,
    device: String,
    bind: SocketAddr,
    peers: Vec<Member>,
}
#[derive(Deserialize)]
pub(super) struct Member {
    id: String,
    pub(super) name: String,
    addr: SocketAddr,
    secret: String,
    #[serde(default)]
    projects: Vec<String>,
}
#[derive(Clone)]
pub(crate) struct Peer {
    member: Arc<Member>,
    client: reqwest::Client,
    mirror: Arc<RwLock<Mirror>>,
}
#[derive(Default)]
struct Mirror {
    board: Value,
    last_seen: i64,
    version: i64,
    hashes: HashMap<String, String>,
    capabilities: Value,
}
impl Mirror {
    fn replace(&mut self, version: i64, board: Value) {
        self.hashes = ant3_platform::collaboration::workshop::mirrors::task_hashes(&board);
        self.board = board;
        self.version = version;
    }
}

#[derive(Clone)]
pub(crate) struct Group {
    workshop: String,
    device: String,
    peers: Vec<Peer>,
}
fn shares(key: &str, member: &Member) -> bool {
    !key.starts_with("project/")
        || key.split('/').nth(1).is_some_and(|scope| {
            member
                .projects
                .iter()
                .any(|p| p.eq_ignore_ascii_case(scope))
        })
}
mod capabilities;
pub(super) use capabilities::{capabilities, local_capabilities};
mod sync;
pub(super) use sync::{Cursor, snapshot};
fn private(addr: SocketAddr) -> bool {
    matches!(addr.ip(),IpAddr::V4(ip) if ip.octets()[0]==100 && (64..128).contains(&ip.octets()[1]))
}

pub(crate) fn start(
    app: App,
    stop: ant3_plugin_api::CancellationToken,
    gate: ant3_plugin_api::runtime::WorkGate,
) -> ServerResult<Option<Group>> {
    let Some(config) = app
        .store
        .workshop_membership_body()?
        .map(|raw| serde_json::from_str::<Config>(&raw))
        .transpose()?
    else {
        return Ok(None);
    };
    let bind = config.bind;
    validate(&config)?;
    let mut group = Group {
        workshop: config.workshop,
        device: config.device,
        peers: Vec::new(),
    };
    let client = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(25))
        .connect_timeout(Duration::from_secs(5))
        .build()?;
    app.store.prepare_workshop_knowledge()?;
    let peer_ids = config
        .peers
        .iter()
        .map(|member| member.id.clone())
        .collect::<Vec<_>>();
    app.store.cleanup_workshop_ceilings(&peer_ids)?;
    for member in config.peers {
        let saved = app.store.workshop_mirror(&group.workshop, &member.id)?;
        let mut mirror = Mirror::default();
        if let Some((version, body)) = saved {
            mirror.replace(version, serde_json::from_str(&body)?);
        }
        group.peers.push(Peer {
            member: Arc::new(member),
            client: client.clone(),
            mirror: Arc::new(RwLock::new(mirror)),
        });
    }
    let api = routes::task_routes()
        .route("/sync", post(snapshot))
        .route("/knowledge", post(knowledge::search_peer))
        .route("/part/{id}", get(transfers::part))
        .route("/forward/{id}", post(relay::forward))
        .route("/receive/{id}", post(relay::receive))
        .route("/reserve", post(dispatch::reserve))
        .route(crate::link::WORKER_PATH, post(worker::service))
        .route("/api/chat/history", get(chat::history))
        .route(
            "/api/v1/agent-instances/{id}/messages",
            post(handlers::send_message),
        )
        .route(
            "/api/v1/agent-instances/{id}/workspace",
            get(handlers::workspace_files),
        )
        .route(
            "/api/v1/agent-instances/{id}/workspace/file",
            get(handlers::workspace_file),
        )
        .route("/api/v1/runs/{id}", get(handlers::run))
        .route(
            "/api/v1/board/tasks/with-attachments",
            post(handlers::board_create_with_attachments).layer(DefaultBodyLimit::max(
                ant3_platform::board::MAX_ATTACHMENT_BYTES
                    + crate::limits::TASK_MULTIPART_OVERHEAD_BYTES,
            )),
        )
        .route(
            "/api/v1/workspace-artifacts/{id}",
            get(handlers::workspace_artifact),
        )
        .layer(middleware::from_fn_with_state(app.clone(), core_requests))
        .layer(middleware::from_fn_with_state(group.clone(), authorize))
        .layer(middleware::from_fn(localize))
        .layer(Extension(group.clone()))
        .layer(Extension(stop.clone()))
        .layer(Extension(gate.clone()))
        .with_state(app.clone());
    let shutdown = stop.clone();
    tokio::spawn(async move {
        let serving = async move {
            loop {
                if let Ok(listener) = tokio::net::TcpListener::bind(bind).await {
                    let _ = axum::serve(
                        listener,
                        api.clone()
                            .into_make_service_with_connect_info::<SocketAddr>(),
                    )
                    .await;
                }
                tokio::time::sleep(Duration::from_secs(5)).await;
            }
        };
        tokio::select! {_ = shutdown.cancelled()=>{},_=serving=>{}}
    });
    for peer in &group.peers {
        let peer = peer.clone();
        let state = app.clone();
        let group = group.clone();
        let shutdown = stop.clone();
        tokio::spawn(async move {
            let run = async {
                loop {
                    if let Ok(Some(_core)) = state.store.begin_core_operation()
                        && let Err(err) = peer.pull(&group, &state.store).await
                        && peer.online()
                    {
                        peer.mirror.write().unwrap().last_seen = 0;
                        eprintln!("Workshop peer {} unavailable: {err}", peer.member.id);
                    }
                    tokio::time::sleep(Duration::from_secs(3)).await;
                }
            };
            tokio::select! {_=shutdown.cancelled()=>{},_=run=>{}}
        });
    }
    tokio::spawn(dispatch::recover(app.clone(), group.clone(), stop.clone()));
    tokio::spawn(transfers::maintain(
        app.store.clone(),
        group.clone(),
        stop.clone(),
    ));
    let workers = group.peers.clone();
    let group_for_settlement = group.clone();
    tokio::spawn(async move {
        let poll = async {
            let mut running = tokio::task::JoinSet::new();
            loop {
                while running.try_join_next().is_some() {}
                if !app.store.core_enabled().unwrap_or(false) {
                    tokio::time::sleep(Duration::from_millis(1500)).await;
                    continue;
                }
                let free = local_capabilities(&app.store, &app.worker_host, true)
                    .ok()
                    .and_then(|c| c["free"].as_u64())
                    .unwrap_or(0) as usize;
                if let Ok(Some(_core)) = app.store.begin_core_operation()
                    && let Err(e) = participation::settle(&app.store, &group_for_settlement)
                {
                    eprintln!("Workshop settlement: {e}");
                }
                for peer in &workers {
                    if !peer.online() || running.len() >= free {
                        continue;
                    }
                    let Ok(Some(core)) = app.store.begin_core_operation() else {
                        continue;
                    };
                    let Some(model) = app
                        .store
                        .configured_models(&app.models)
                        .1
                        .default_provider()
                    else {
                        continue;
                    };
                    let Ok(permit) = gate.clone().try_read_owned() else {
                        continue;
                    };
                    let protocol_version = worker::WORKER_PROTOCOL_VERSION;
                    let remote_workspace = {
                        let mirror = peer.mirror.read().unwrap();
                        if mirror.capabilities["worker_protocol_version"] != protocol_version { continue; }
                        let tools = serde_json::from_value::<Vec<String>>(mirror.capabilities["temporary_workspace_tools"].clone()).unwrap_or_default();
                        ant3_platform::worker_runtime::supports_temporary_workspace(&tools)
                    };
                    let tools: Vec<String> = ant3_platform::worker_runtime::temporary_workspace_tools(&app.worker_host)
                        .into_iter().map(str::to_owned).collect();
                    let temporary_workspace = remote_workspace && ant3_platform::worker_runtime::supports_temporary_workspace(&tools);
                    let offer = if temporary_workspace {
                        worker::Operation::OfferTemporaryWorkspace { protocol_version, tools }
                    } else {
                        worker::Operation::Offer { protocol_version }
                    };
                    if let Ok(value) = peer.worker(&offer).await
                        && !value.is_null()
                        && let Ok(assignment) = serde_json::from_value(value)
                    {
                        let peer = peer.clone();
                        let store = temporary_workspace.then(|| app.worker_host.clone());
                        running.spawn(async move {
                            let _permit = permit;
                            let _core = core;
                            let transport =
                                remote_worker::Transport::workshop(&peer, store.as_ref());
                            if let Err(err) = ant3_platform::worker_runtime::execute_remote(
                                &transport,
                                model.clone(),
                                assignment,
                            )
                            .await
                            {
                                eprintln!("Workshop execution: {err}");
                            }
                        });
                    }
                }
                tokio::time::sleep(Duration::from_millis(1500)).await;
            }
        };
        tokio::select! {_=stop.cancelled()=>{},_=poll=>{}}
    });
    Ok(Some(group))
}

async fn core_requests(State(app): State<App>, req: Request, next: Next) -> Response {
    let path = req.uri().path();
    let new_core_work = matches!(path, "/sync" | "/knowledge" | "/reserve")
        || path.starts_with("/part/")
        || path.starts_with("/forward/")
        || path.starts_with("/receive/")
        || (req.method() == Method::POST
            && matches!(
                path,
                "/api/v1/board/tasks" | "/api/v1/board/tasks/with-attachments"
            ));
    if new_core_work {
        let _core = match app.store.require_core_operation() {
            Ok(core) => core,
            Err(error) => return ApiError::from(error).into_response(),
        };
        return next.run(req).await;
    }
    next.run(req).await
}

async fn authorize(
    State(group): State<Group>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    mut req: Request,
    next: Next,
) -> Response {
    let Some(peer) = group.peers.iter().find(|p| {
        p.member.addr.ip() == addr.ip()
            && req.headers().get(header::AUTHORIZATION).is_some_and(|h| {
                auth::constant_time_eq(
                    h.as_bytes(),
                    format!("Bearer {}", p.member.secret).as_bytes(),
                )
            })
    }) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    req.headers_mut().insert(
        crate::link::WORKER_ID_HEADER,
        peer.member.id.parse().unwrap(),
    );
    req.extensions_mut().insert(peer.member.clone());
    next.run(req).await
}
impl Peer {
    fn online(&self) -> bool {
        now() - self.mirror.read().unwrap().last_seen < 15000
    }
    fn request(&self, method: reqwest::Method, path: &str) -> reqwest::RequestBuilder {
        self.client
            .request(method, format!("http://{}{path}", self.member.addr))
            .bearer_auth(&self.member.secret)
    }
    pub(crate) async fn worker(&self, op: &worker::Operation) -> ServerResult<Value> {
        Ok(self
            .request(reqwest::Method::POST, crate::link::WORKER_PATH)
            .json(op)
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?)
    }
}

impl Group {
    // Pool entries are ants. A runtime contributes a roster and a connectivity
    // observation, never a participant of its own. Keep disconnected ants
    // visible but unavailable, including after restoring a cached mirror.
    fn with_mirrors<T>(
        &self,
        project: impl FnOnce(&[ant3_platform::collaboration::workshop::mirrors::MirrorView<'_>]) -> T,
    ) -> T {
        let mirrors: Vec<_> = self
            .peers
            .iter()
            .map(|peer| {
                let online = peer.online();
                (peer, online, peer.mirror.read().unwrap())
            })
            .collect();
        let views: Vec<_> = mirrors
            .iter()
            .map(|(peer, online, mirror)| {
                ant3_platform::collaboration::workshop::mirrors::MirrorView {
                    id: &peer.member.id,
                    name: &peer.member.name,
                    online: *online,
                    version: mirror.version,
                    capabilities: &mirror.capabilities,
                    board: &mirror.board,
                }
            })
            .collect();
        project(&views)
    }

    pub(super) fn pool(&self, local: Value) -> Value {
        self.with_mirrors(|peers| {
            ant3_platform::collaboration::workshop::mirrors::pool(
                &self.workshop,
                &self.device,
                local,
                peers,
            )
        })
    }

    pub(super) fn merge(&self, board: &mut Value) {
        self.with_mirrors(|peers| {
            ant3_platform::collaboration::workshop::mirrors::merge(
                &self.workshop,
                &self.device,
                board,
                peers,
            )
        });
        participation::project(self, board);
    }

    fn owner(&self, id: &str) -> Option<&Peer> {
        self.peers.iter().find(|p| {
            let m = p.mirror.read().unwrap();
            m.board["agents"].as_array().is_some_and(|agents| {
                agents
                    .iter()
                    .any(|a| a["instance_id"] == id || a["run_id"] == id)
            }) || ["tasks", "artifacts", "completed_work"].iter().any(|key| {
                m.board[*key]
                    .as_array()
                    .is_some_and(|ts| ts.iter().any(|t| t["id"] == id))
            })
        })
    }
}
pub(super) async fn route(State(app): State<App>, req: Request, next: Next) -> Response {
    let Some(group) = req.extensions().get::<Group>().cloned() else {
        if req.headers().contains_key("x-ant3-execution-device") {
            return fault(404, "unknown_execution_device").into_response();
        }
        return next.run(req).await;
    };
    let _core = if req.method() == Method::POST
        && matches!(
            req.uri().path(),
            "/api/v1/board/tasks" | "/api/v1/board/tasks/with-attachments"
        ) {
        match app.store.require_core_operation() {
            Ok(core) => Some(core),
            Err(error) => return ApiError::from(error).into_response(),
        }
    } else {
        None
    };
    let (parts, body) = req.into_parts();
    let path = parts.uri.path();
    let mut id = path
        .strip_prefix("/api/v1/board/tasks/")
        .and_then(|s| s.split('/').next())
        .map(str::to_owned);
    for prefix in ["/api/v1/agent-instances/", "/api/v1/runs/"] {
        if let Some(rest) = path.strip_prefix(prefix) {
            id = rest.split('/').next().map(str::to_owned)
        }
    }
    if let Some(artifact) = path.strip_prefix("/api/v1/workspace-artifacts/") {
        id = Some(
            ant3_plugin_api::identity::id_suffix(artifact, "fileartifact_")
                .unwrap_or(artifact)
                .to_owned(),
        );
    }
    if path == "/api/chat/history" {
        id = parts
            .uri
            .query()
            .and_then(|q| q.split('&').find_map(|s| s.strip_prefix("root_id=")))
            .map(str::to_owned);
    }
    let mut target = None;
    let multipart = path == "/api/v1/board/tasks/with-attachments";
    let max_body = if multipart {
        ant3_platform::board::MAX_ATTACHMENT_BYTES + crate::limits::TASK_MULTIPART_OVERHEAD_BYTES
    } else {
        crate::limits::HTTP_JSON_BYTES
    };
    let body = if multipart {
        let Ok(bytes) = axum::body::to_bytes(body, max_body).await else {
            return StatusCode::PAYLOAD_TOO_LARGE.into_response();
        };
        use axum::extract::FromRequest;
        let mut copy = Request::new(Body::from(bytes.clone()));
        *copy.headers_mut() = parts.headers.clone();
        if let Ok(mut fields) = axum::extract::Multipart::from_request(copy, &()).await {
            while let Ok(Some(field)) = fields.next_field().await {
                if matches!(field.name(), Some("task" | "interaction" | "conversation")) {
                    let targets_task = field.name() != Some("task");
                    if let Ok(data) = field.bytes().await
                        && let Ok(v) = serde_json::from_slice::<Value>(&data)
                    {
                        id = v[if targets_task {
                            "task_id"
                        } else {
                            "continue_task_id"
                        }]
                        .as_str()
                        .or_else(|| {
                            ant3_platform::collaboration::workshop::board::task_reference(
                                v["instructions"].as_str()?,
                            )
                            .map(|x| x.0)
                        })
                        .map(str::to_owned);
                    }
                    break;
                }
            }
        }
        // Keep the original multipart bytes intact. The routing header is consumed
        // here, so older workshop peers receive an ordinary attachment upload.
        if let Some(device) = parts.headers.get("x-ant3-execution-device") {
            let Ok(device) = device.to_str() else {
                return fault(400, "invalid_execution_device").into_response();
            };
            if id.is_some() || device.is_empty() {
                return fault(400, "invalid_execution_device").into_response();
            }
            if device != group.device {
                target = group.peers.iter().find(|p| p.member.id == device);
                if target.is_none() {
                    return fault(404, "unknown_execution_device").into_response();
                }
            }
        }
        Body::from(bytes)
    } else if path == "/api/v1/board/tasks" {
        let Ok(bytes) = axum::body::to_bytes(body, max_body).await else {
            return StatusCode::PAYLOAD_TOO_LARGE.into_response();
        };
        if let Ok(mut v) = serde_json::from_slice::<Value>(&bytes) {
            id = v["continue_task_id"]
                .as_str()
                .or_else(|| {
                    ant3_platform::collaboration::workshop::board::task_reference(
                        v["instructions"].as_str()?,
                    )
                    .map(|x| x.0)
                })
                .map(str::to_owned);
            if let Some(device) = v.as_object_mut().and_then(|o| o.remove("execution_device")) {
                if id.is_some() {
                    return fault(400, "invalid_execution_device").into_response();
                }
                if device.is_array() || device == "all" {
                    return fault(400, "invalid_execution_device").into_response();
                }
                if device == "auto" {
                    return match dispatch::automatic(&app, &group, &parts.headers, v).await {
                        Ok(r) => r,
                        Err(e) => e.into_response(),
                    };
                }
                if device != group.device {
                    target = group.peers.iter().find(|p| device == p.member.id);
                    if target.is_none() {
                        return fault(404, "unknown_execution_device").into_response();
                    }
                }
                Body::from(v.to_string())
            } else {
                Body::from(bytes)
            }
        } else {
            Body::from(bytes)
        }
    } else {
        body
    };
    let Some(peer) = target.or_else(|| id.as_deref().and_then(|id| group.owner(id))) else {
        return next.run(Request::from_parts(parts, body)).await;
    };
    let get = parts.method == axum::http::Method::GET;
    if get
        && path.starts_with("/api/v1/workspace-artifacts/")
        && parts.uri.query() == Some("download=true")
        && let Some(file) = id.as_deref()
        && let Some(response) = transfers::offline(&app.store, &group, file)
    {
        return response;
    }
    let mut remote = peer.request(parts.method, parts.uri.path_and_query().unwrap().as_str());
    for name in ["idempotency-key", "content-type", "accept-language"] {
        if let Some(h) = parts.headers.get(name) {
            remote = remote.header(name, h)
        }
    }
    let mut fallback = None;
    if !get {
        let Ok(bytes) = axum::body::to_bytes(body, max_body).await else {
            return StatusCode::PAYLOAD_TOO_LARGE.into_response();
        };
        if path == "/api/v1/board/tasks"
            && let Ok(key) = handlers::key(&parts.headers)
            && let Ok(task) = serde_json::from_slice(&bytes)
        {
            fallback = Some(relay::Call::Publish {
                key: key.to_owned(),
                task,
            });
        }
        remote = remote.body(bytes);
    }
    if let Ok(reply) = remote.send().await {
        let mut response = Response::builder().status(reply.status());
        for name in [
            "content-type",
            "content-disposition",
            "content-language",
            "cache-control",
        ] {
            if let Some(h) = reply.headers().get(name) {
                response = response.header(name, h)
            }
        }
        return response
            .body(Body::from_stream(reply.bytes_stream()))
            .unwrap();
    }
    if get
        && path.starts_with("/api/v1/workspace-artifacts/")
        && let Some(id) = id.as_ref()
        && let Ok(query) = Query::<handlers::ArtifactQuery>::try_from_uri(&parts.uri)
        && let Ok(response) =
            relay::artifact(&group, peer, id.clone(), query.download == Some(true)).await
    {
        return response;
    }
    if let Some(op) = fallback
        && let Ok((status, value)) = relay::call(&group, peer, op).await
    {
        return (status, Json(value)).into_response();
    }
    if get
        && parts.uri.query().is_none()
        && let Some(id) = id
        && path == format!("/api/v1/board/tasks/{id}")
        && let Some(task) = peer.mirror.read().unwrap().board["tasks"]
            .as_array()
            .and_then(|ts| ts.iter().find(|t| t["id"] == id))
    {
        let mut cached = task.clone();
        cached["offline"] = json!(true);
        return Json(cached).into_response();
    }
    (
        StatusCode::SERVICE_UNAVAILABLE,
        Json(json!({"error":{"code":"workshop_source_unreachable","device":peer.member.name}})),
    )
        .into_response()
}

fn digest(value: &Value) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(value.to_string().as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn validate(config: &Config) -> ServerResult<()> {
    Uuid::parse_str(&config.workshop)?;
    Uuid::parse_str(&config.device)?;
    if !private(config.bind) || config.bind.port() == 0 || config.peers.len() > 16 {
        return Err("Invalid workshop network".into());
    }
    for (i, m) in config.peers.iter().enumerate() {
        Uuid::parse_str(&m.id)?;
        if m.projects.len() > 32
            || m.projects.iter().any(|p| {
                p.trim() != p || p.is_empty() || p.contains('/') || p == "*" || p.len() > 128
            })
            || m.id == config.device
            || !private(m.addr)
            || m.addr.port() == 0
            || m.addr.ip() == config.bind.ip()
            || m.secret.len() != 64
            || !m.secret.bytes().all(|b| b.is_ascii_hexdigit())
            || config.peers[..i]
                .iter()
                .any(|p| p.id == m.id || p.addr.ip() == m.addr.ip() || p.secret == m.secret)
        {
            return Err("Invalid workshop member".into());
        }
    }
    Ok(())
}

pub fn configure_workshop(dir: &std::path::Path, raw: Option<&str>) -> ServerResult<Value> {
    let db = ant3_storage::Database::open(&ant3_storage::database::path(dir))?;
    if let Some(raw) = raw {
        let config: Config =
            serde_json::from_str(raw).map_err(|_| "Expected workshop configuration on stdin")?;
        validate(&config)?;
        db.save_workshop_membership(raw)?;
        Ok(json!({"workshop":config.workshop,"device":config.device,"peers":config.peers.len()}))
    } else {
        db.clear_workshop_membership()?;
        Ok(json!({"joined":false}))
    }
}
