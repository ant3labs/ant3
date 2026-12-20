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
use ant3_domain::now;
use axum::{Extension, body::Body, extract::ConnectInfo};
use rusqlite::{OptionalExtension, Transaction, params};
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
        self.hashes = board["tasks"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|task| Some((task["id"].as_str()?.to_owned(), digest(task))))
            .collect();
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
fn capabilities(app: &App) -> ant3_platform::domain::PResult<Value> {
    local_capabilities(
        &app.store,
        app.store
            .configured_models(&app.models)
            .1
            .default_provider()
            .is_some(),
    )
}
fn local_capabilities(store: &Store, model: bool) -> ant3_platform::domain::PResult<Value> {
    let folders = store
        .colony_folders()?
        .into_iter()
        .filter_map(|f| {
            std::path::Path::new(&f.path)
                .file_name()?
                .to_str()
                .map(|s| digest(&json!(s.to_lowercase())))
        })
        .collect::<Vec<_>>();
    let settings = store.settings_config()?;
    let permissions = settings.ant_permissions;
    let cost = settings.energy.unknown_cost.max(1);
    let effective = store.workshop_permissions(ant3_domain::AntKind::Worker)?;
    let busy = store.transaction(|tx| {
        Ok(tx.query_row(
            "SELECT count(*) FROM runs WHERE state IN ('queued','running')",
            [],
            |r| r.get::<_, usize>(0),
        )?)
    })?;
    Ok(
        json!({"os":std::env::consts::OS,"arch":std::env::consts::ARCH,"device_kind":ant3_link::device_kind(),
        "model":model,"scratch_v1":ant3_worker::Scratch::enabled(store),
        "permissions":permissions,"effective":effective,"cost":cost,"free":ant3_platform::limits::WORKERS.saturating_sub(busy),"folders":folders,
        "xcode":std::path::Path::new("/Applications/Xcode.app/Contents/Developer").exists()}),
    )
}
fn private(addr: SocketAddr) -> bool {
    matches!(addr.ip(),IpAddr::V4(ip) if ip.octets()[0]==100 && (64..128).contains(&ip.octets()[1]))
}

pub(crate) fn start(
    app: App,
    stop: ant3::CancellationToken,
    gate: ant3_worker::WorkGate,
) -> ServerResult<Option<Group>> {
    let Some(config) = app.store.transaction(|tx| {
        if !tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name='workshop_membership')",
            [],
            |r| r.get::<_, bool>(0),
        )? {
            return Ok(None);
        }
        let raw: Option<String> = tx
            .query_row("SELECT body FROM workshop_membership WHERE id=1", [], |r| {
                r.get(0)
            })
            .optional()?;
        raw.map(|s| serde_json::from_str::<Config>(&s))
            .transpose()
            .map_err(Into::into)
    })?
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
    app.store.transaction(|tx| {
        tx.execute_batch("CREATE TABLE IF NOT EXISTS workshop_commands(workshop TEXT,key TEXT,fingerprint TEXT,owner TEXT,body TEXT,created_at INTEGER,status INTEGER,PRIMARY KEY(workshop,key)); CREATE TABLE IF NOT EXISTS workshop_mirrors(workshop TEXT,peer TEXT,version INTEGER,body TEXT,PRIMARY KEY(workshop,peer));
        CREATE TEMP TABLE IF NOT EXISTS workshop_knowledge(workshop TEXT,peer TEXT,topic TEXT,aspect TEXT,body TEXT,seen INTEGER,PRIMARY KEY(workshop,peer,topic,aspect));
        CREATE TABLE IF NOT EXISTS workshop_records(workshop TEXT,key TEXT,body TEXT,PRIMARY KEY(workshop,key));
        CREATE TABLE IF NOT EXISTS workshop_successors(workshop TEXT,key TEXT,run TEXT,fingerprint TEXT,target TEXT,expires INTEGER,body TEXT,PRIMARY KEY(workshop,run),UNIQUE(workshop,key));
        CREATE TABLE IF NOT EXISTS workshop_lineage(workshop TEXT,task TEXT UNIQUE,agent TEXT,previous_run TEXT,PRIMARY KEY(workshop,previous_run));
        CREATE TABLE IF NOT EXISTS workshop_replicas(workshop TEXT,source TEXT,artifact TEXT,digest TEXT,bytes INTEGER,verified_at INTEGER,PRIMARY KEY(workshop,artifact,digest));
        CREATE TABLE IF NOT EXISTS workshop_chunks(workshop TEXT,artifact TEXT,digest TEXT,offset INTEGER,body BLOB,PRIMARY KEY(workshop,artifact,digest,offset));
        CREATE TABLE IF NOT EXISTS workshop_chunk_hashes(workshop TEXT,artifact TEXT,digest TEXT,offset INTEGER,checksum TEXT NOT NULL,PRIMARY KEY(workshop,artifact,digest,offset),FOREIGN KEY(workshop,artifact,digest,offset) REFERENCES workshop_chunks(workshop,artifact,digest,offset) ON DELETE CASCADE);
        CREATE TABLE IF NOT EXISTS workshop_participation(workshop TEXT,root TEXT,task TEXT UNIQUE,device TEXT,members TEXT,input TEXT,expires INTEGER,sent INTEGER DEFAULT 0,PRIMARY KEY(workshop,root));
        CREATE TABLE IF NOT EXISTS workshop_activity_cursor(workshop TEXT,peer TEXT,seq INTEGER,PRIMARY KEY(workshop,peer));
        CREATE TABLE IF NOT EXISTS workshop_chat(workshop TEXT,peer TEXT,seq INTEGER,local_seq INTEGER,PRIMARY KEY(workshop,peer,seq));")?;
        Ok(())
    })?;
    app.store.transaction(|tx| {
        let keys = tx
            .prepare("SELECT key FROM settings WHERE key LIKE 'workshop-ceiling:%'")?
            .query_map([], |r| r.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        for key in keys {
            if !config
                .peers
                .iter()
                .any(|m| key == format!("workshop-ceiling:{}", m.id))
            {
                tx.execute("DELETE FROM settings WHERE key=?", [key])?;
            }
        }
        Ok(())
    })?;
    for member in config.peers {
        let saved = app.store.transaction(|tx| {
            Ok(tx
                .query_row(
                    "SELECT version,body FROM workshop_mirrors WHERE workshop=? AND peer=?",
                    params![group.workshop, member.id],
                    |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)),
                )
                .optional()?)
        })?;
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
        .route(ant3_link::WORKER_PATH, post(worker::service))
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
                    + ant3_domain::limits::TASK_MULTIPART_OVERHEAD_BYTES,
            )),
        )
        .route(
            "/api/v1/workspace-artifacts/{id}",
            get(handlers::workspace_artifact),
        )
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
                    if let Err(err) = peer.pull(&group, &state.store).await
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
                let free = local_capabilities(&app.store, true)
                    .ok()
                    .and_then(|c| c["free"].as_u64())
                    .unwrap_or(0) as usize;
                if let Err(e) = participation::settle(&app.store, &group_for_settlement) {
                    eprintln!("Workshop settlement: {e}");
                }
                for peer in &workers {
                    if !peer.online() || running.len() >= free {
                        continue;
                    }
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
                    let workspace=ant3_worker::Scratch::enabled(&app.store) && peer.mirror.read().unwrap().capabilities["scratch_v1"]==true;
                    let offer=if workspace {worker::Operation::OfferWorkspace} else {worker::Operation::Offer};
                    if let Ok(value) = peer.worker(&offer).await
                        && !value.is_null()
                        && let Ok(assignment) = serde_json::from_value(value)
                    {
                        let peer = peer.clone();
                        let store=workspace.then(||app.store.clone());
                        running.spawn(async move {
                            let _permit = permit;
                            let transport = remote_worker::Transport::Workshop(&peer,store.as_ref());
                            if let Err(err) =
                                remote_worker::execute(&transport, model.as_ref(), assignment).await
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
    req.headers_mut()
        .insert(ant3_link::WORKER_ID_HEADER, peer.member.id.parse().unwrap());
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
            .request(reqwest::Method::POST, ant3_link::WORKER_PATH)
            .json(op)
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?)
    }
}

#[derive(Deserialize, Serialize, Clone, Debug, PartialEq)]
struct Record {
    generation: i64,
    author: String,
    value: Value,
}

type Records = HashMap<String, Record>;
fn records(
    tx: &Transaction<'_>,
    group: &Group,
    incoming: Records,
) -> ant3_platform::domain::PResult<Records> {
    let mut stored = Records::new();
    let mut stmt = tx.prepare("SELECT key,body FROM workshop_records WHERE workshop=? AND key NOT LIKE 'options/%'")?;
    for row in stmt.query_map([&group.workshop], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
    })? {
        let (key, body) = row?;
        stored.insert(key, serde_json::from_str(&body)?);
    }
    let mut local = HashMap::new();
    for (key, value) in ant3_platform::settings::Settings::workshop_sections(tx)? {
        local.insert(format!("policy/{key}"), value);
    }
    let mut current=tx.prepare("SELECT 'doc/'||id,json_object('name',name,'text',text) FROM colony_memory_documents
        UNION ALL SELECT 'pref/'||id,json_object('name',name,'text',text,'scope',scope,'observed',observed_at,'expires',expires_at,'corrected',corrected) FROM learned_memory WHERE kind='user' AND text IS NOT NULL
        UNION ALL SELECT 'project/'||lower(scope)||'/'||id,json_object('name',name,'kind',kind,'scope',scope,'text',text,'observed',observed_at,'expires',expires_at,'corrected',corrected)
            FROM learned_memory WHERE kind IN ('procedure','failure') AND text IS NOT NULL AND scope!='*' AND instr(scope,'/')=0 AND instr(text,'/')=0
        UNION ALL SELECT key,json_quote(json_extract(value,'$.instructions')) FROM settings WHERE key LIKE 'preset-configuration:%'")?;
    for row in current.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))? {
        let (key, body) = row?;
        let value = serde_json::from_str::<Value>(&body)?;
        local.insert(key, value);
    }
    for key in stored.keys() {
        if key.starts_with("doc/") || key.starts_with("pref/") || key.starts_with("project/") {
            local.entry(key.clone()).or_insert(Value::Null);
        }
    }
    let save = |key: &str, record: &Record| -> ant3_platform::domain::PResult<()> {
        tx.execute("INSERT INTO workshop_records VALUES(?,?,?) ON CONFLICT(workshop,key) DO UPDATE SET body=excluded.body",params![group.workshop,key,serde_json::to_string(record)?])?;
        Ok(())
    };
    let defaults = ant3_platform::settings::Settings::default().to_json();
    for (key, value) in local {
        let old = stored.get(&key);
        if old.map_or(value.is_null(), |r| r.value == value) {
            continue;
        }
        let rec = Record {
            generation: old.map_or_else(
                || {
                    if key
                        .strip_prefix("policy/")
                        .is_some_and(|section| defaults[section] == value)
                    {
                        0
                    } else {
                        1
                    }
                },
                |r| r.generation.saturating_add(1),
            ),
            author: group.device.clone(),
            value,
        };
        save(&key, &rec)?;
        stored.insert(key, rec);
    }
    for (key, rec) in incoming {
        let v = &rec.value;
        if let Some(project) = key.strip_prefix("project/") {
            let Some((scope, _)) = project.split_once('/') else {
                continue;
            };
            if scope.is_empty()
                || scope == "*"
                || (!v.is_null()
                    && (!matches!(v["kind"].as_str(), Some("procedure" | "failure"))
                        || v["scope"]
                            .as_str()
                            .is_none_or(|s| s.to_lowercase() != scope)
                        || v["text"].as_str().is_none_or(|s| s.contains('/'))))
            {
                continue;
            }
        }
        let rank = |r: &Record| {
            (
                r.generation,
                r.value.is_null(),
                r.value["corrected"] == 1,
                r.author.clone(),
            )
        };
        if stored.get(&key).is_some_and(|old| rank(old) >= rank(&rec)) {
            continue;
        }
        let name = v["name"].as_str().unwrap_or_default();
        let text = v["text"].as_str().unwrap_or_default();
        if let Some(section) = key.strip_prefix("policy/") {
            if !ant3_platform::settings::Settings::apply_workshop_section(tx, section, v)? {
                continue;
            }
        } else if let Some(id) = key.strip_prefix("doc/") {
            if id != "legacy" && Uuid::parse_str(id).is_err() {
                continue;
            }
            if v.is_null() {
                tx.execute("DELETE FROM colony_memory_documents WHERE id=?", [id])?;
            } else if !name.is_empty() && name.len() <= 160 && text.len() <= 8192 {
                let fits:bool=tx.query_row("SELECT count(*)<32 AND coalesce(sum(length(cast(text as blob))+length(cast(name as blob))),0)+?<=32768 AND count(*) FILTER(WHERE name=? COLLATE NOCASE)=0 FROM colony_memory_documents WHERE id<>?",params![text.len()+name.len(),name,id],|r|r.get(0))?;
                if !fits {
                    continue;
                }
                tx.execute("INSERT INTO colony_memory_documents(id,name,text) VALUES(?,?,?) ON CONFLICT(id) DO UPDATE SET name=excluded.name,text=excluded.text,revision=revision+1",params![id,name,text])?;
            } else {
                continue;
            }
        } else if let Some(id) = key
            .strip_prefix("pref/")
            .or_else(|| key.strip_prefix("project/")?.split_once('/').map(|x| x.1))
        {
            let kind = if key.starts_with("pref/") {
                "user"
            } else {
                v["kind"].as_str().unwrap_or("")
            };
            if !id.starts_with("learned-") {
                continue;
            }
            if v.is_null() {
                if let std::collections::hash_map::Entry::Vacant(e) = stored.entry(key.clone()) {
                    save(&key, &rec)?;
                    e.insert(rec);
                    continue;
                }
                tx.execute("UPDATE learned_memory SET kind=NULL,name=NULL,text=NULL,scope=NULL,evidence=NULL,observed_at=NULL,expires_at=NULL,source_run=NULL,revision=revision+1 WHERE id=? AND ((? AND kind='user') OR (NOT ? AND kind IN ('procedure','failure') AND lower(scope)=?))",params![id,kind=="user",kind=="user",key.split('/').nth(1)])?;
            } else {
                if name.is_empty()
                    || text.len() > 8192
                    || !matches!(kind, "user" | "procedure" | "failure")
                    || v["observed"].as_i64().is_none()
                    || v["scope"].as_str().is_none()
                {
                    continue;
                }
                let n=tx.execute("INSERT INTO learned_memory(id,kind,scope,name,text,observed_at,expires_at,corrected) VALUES(?,?,?,?,?,?,?,?)
                    ON CONFLICT(id) DO UPDATE SET scope=excluded.scope,name=excluded.name,text=excluded.text,observed_at=excluded.observed_at,expires_at=excluded.expires_at,corrected=excluded.corrected,revision=revision+1 WHERE kind=excluded.kind AND (kind='user' OR scope=excluded.scope)",
                    params![id,kind,v["scope"].as_str(),name,text,v["observed"].as_i64(),v["expires"].as_i64(),v["corrected"].as_i64().unwrap_or(0)])?;
                if n == 0 {
                    continue;
                }
            }
        } else if let Some(preset) = key.strip_prefix("preset-configuration:") {
            if !v.is_null() && v.as_str().is_none_or(|s| s.len() > 8192) {
                continue;
            }
            let n=tx.execute("INSERT INTO settings(key,value,updated_at) SELECT ?1,json_object('instructions',?2,'agent_only',json('false')),?3 WHERE EXISTS(SELECT 1 FROM presets WHERE name||'@'||version=?4 AND retired=0)
                ON CONFLICT(key) DO UPDATE SET value=json_set(settings.value,'$.instructions',?2),updated_at=?3",params![key,v.as_str(),now(),preset])?;
            if n == 0 {
                continue;
            }
        } else {
            continue;
        }
        save(&key, &rec)?;
        stored.insert(key, rec);
    }
    Ok(stored)
}

#[derive(Deserialize, Serialize)]
struct Cursor {
    #[serde(default)]
    activity: i64,
    tasks: HashMap<String, String>,
    version: i64,
    chat: i64,
}
#[derive(Deserialize, Serialize)]
struct Snapshot {
    #[serde(default)]
    knowledge: Vec<Value>,
    #[serde(default)]
    activity: Vec<participation::Activity>,
    #[serde(default)]
    offers: Vec<participation::Offer>,
    #[serde(default)]
    checkpoints: Vec<checkpoints::Checkpoint>,
    workshop: String,
    device: String,
    version: i64,
    board: Option<Value>,
    records: Records,
    messages: Vec<(i64, i64, String)>,
    #[serde(default)]
    presets: Vec<Value>,
    #[serde(default)]
    experience: Vec<(String, String, u32, u32, i64)>,
    #[serde(default)]
    capabilities: Value,
}
async fn snapshot(
    State(app): State<App>,
    Extension(group): Extension<Group>,
    Extension(member): Extension<Arc<Member>>,
    Json(cursor): Json<Cursor>,
) -> PResult<Json<Snapshot>> {
    let (version,records,messages)=app.store.transaction(|tx|{
        let records=records(tx,&group,Records::new())?;
        let version=tx.query_row("SELECT coalesce(max(seq),0) FROM events",[],|r|r.get::<_,i64>(0))?;
        let mut stmt=tx.prepare("SELECT seq,at,body FROM events e WHERE seq>? AND kind='chat.message' AND NOT EXISTS(SELECT 1 FROM workshop_chat WHERE local_seq=e.seq) ORDER BY seq LIMIT 64")?;
        let messages=stmt.query_map([cursor.chat],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?)))?.collect::<Result<Vec<_>,_>>()?;
        Ok((version,records,messages))
    })?;
    let board = if cursor.version != version || version == 0 {
        let mut board = app.store.board_snapshot()?;
        participation::annotate(&app.store, &group, &mut board)?;
        board["swarm_pool"] = app.store.swarm_pool()?;
        board["artifacts"] = Value::Array(Library::Files.local(&app.store)?);
        board["completed_work"] = Value::Array(Library::Work.local(&app.store)?);
        if let Some(tasks) = board["tasks"].as_array_mut() {
            for t in tasks {
                t.as_object_mut().unwrap().remove("trace");
                let hash = digest(t);
                if cursor.tasks.get(t["id"].as_str().unwrap_or("")) == Some(&hash) {
                    *t = json!({"cached":t["id"]});
                }
            }
        }
        Some(board)
    } else {
        None
    };
    let presets=app.store.transaction(|tx|{
        let mut q=tx.prepare("SELECT body FROM presets WHERE retired=0 AND name NOT IN ('default-ant','queen-ant','soldier-ant','worker-ant')")?;
        let mut items=vec![];
        for row in q.query_map([],|r|r.get::<_,String>(0))?{
            let mut value:Value=serde_json::from_str(&row?)?;
            if let Some(o)=value.as_object_mut(){
                o.retain(|k,v|!v.is_null() && matches!(k.as_str(),"name"|"version"|"purpose"|"objective"|"instructions"|"protocol"|"parameters_schema"|"parameter_defaults"|"plugins"|"plugin"));
                items.push(value);
            }
        }
        Ok(items)
    })?;
    let experience=app.store.transaction(|tx|{
        let mut q=tx.prepare("SELECT preset_name,preset_version,successes,failures,energy_spent FROM preset_experience")?;
        Ok(q.query_map([],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?)))?.collect::<Result<Vec<_>,_>>()?)
    })?;
    let records = records
        .into_iter()
        .filter(|(k, r)| {
            shares(k, &member) && (!k.starts_with("project/") || r.author == group.device)
        })
        .collect();
    let knowledge = knowledge::authorized(&app.store, &member)?;
    let capabilities = capabilities(&app)?;
    Ok(Json(Snapshot {
        knowledge,
        activity: participation::activity(&app.store, &group, &member, cursor.activity)?,
        checkpoints: checkpoints::pending(&app.store, &group, &member)?,
        offers: participation::offers(&app.store, &group, &member.id)?
            .into_iter()
            .filter(|o| o.participants.contains(&member.id))
            .collect(),
        experience,
        presets,
        capabilities,
        workshop: group.workshop,
        device: group.device,
        version,
        board,
        records,
        messages,
    }))
}

impl Peer {
    async fn pull(&self, group: &Group, store: &Store) -> ServerResult<()> {
        let id = &self.member.id;
        let chat = store.transaction(|tx| {
            Ok(tx.query_row(
                "SELECT coalesce(max(seq),0) FROM workshop_chat WHERE workshop=? AND peer=?",
                params![group.workshop, id],
                |r| r.get(0),
            )?)
        })?;
        let version = {
            let m = self.mirror.read().unwrap();
            if m.board.get("completed_work").is_some() {
                m.version
            } else {
                -1
            }
        };
        let tasks = self.mirror.read().unwrap().hashes.clone();
        let activity = store.transaction(|tx| {
            Ok(tx
                .query_row(
                    "SELECT seq FROM workshop_activity_cursor WHERE workshop=? AND peer=?",
                    params![group.workshop, id],
                    |r| r.get(0),
                )
                .optional()?
                .unwrap_or(0))
        })?;
        let cursor = Cursor {
            activity,
            version,
            chat,
            tasks,
        };
        // A cold or disconnected mirror may need several deltas before it catches up.
        let timeout = if self.online() { 7 } else { 25 };
        let direct = async {
            self.request(reqwest::Method::POST, "/sync")
                .timeout(Duration::from_secs(timeout))
                .json(&cursor)
                .send()
                .await?
                .error_for_status()?
                .json::<Snapshot>()
                .await
        }
        .await;
        let mut snapshot = match direct {
            Ok(value) => value,
            Err(err) => match relay::call(group, self, relay::Call::Sync(cursor)).await {
                Ok((StatusCode::OK, value)) => serde_json::from_value(value)?,
                _ => return Err(err.into()),
            },
        };
        if snapshot.workshop != group.workshop || snapshot.device != *id {
            return Err("Workshop identity mismatch".into());
        }
        for definition in snapshot.presets {
            let missing = store.transaction(|tx| {
                Ok(tx.query_row(
                    "SELECT NOT EXISTS(SELECT 1 FROM presets WHERE name=? AND version=?)",
                    params![definition["name"].as_str(), definition["version"].as_str()],
                    |r| r.get::<_, bool>(0),
                )?)
            })?;
            if missing {
                let _ = store.publish_definition(definition);
            }
        }
        if let Some(tasks) = snapshot
            .board
            .as_mut()
            .and_then(|b| b["tasks"].as_array_mut())
        {
            let mirror = self.mirror.read().unwrap();
            let cached: HashMap<_, _> = mirror.board["tasks"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|t| Some((t["id"].as_str()?, t)))
                .collect();
            for task in tasks {
                if let Some(id) = task["cached"].as_str() {
                    *task = (*cached.get(id).ok_or("Unknown workshop delta")?).clone();
                }
            }
        }
        let body = snapshot
            .board
            .as_ref()
            .map(serde_json::to_string)
            .transpose()?;
        store.transaction(|tx|{
            if let Some(value)=snapshot.capabilities.get("permissions"){
                let rights:ant3_domain::permissions::AntPermissions=serde_json::from_value(value.clone())?;
                tx.execute("INSERT INTO settings(key,value,updated_at) VALUES(?,?,?) ON CONFLICT(key) DO UPDATE SET value=excluded.value,updated_at=excluded.updated_at WHERE settings.value!=excluded.value",
                    params![format!("workshop-ceiling:{id}"),serde_json::to_string(&rights)?,now()])?;
            }
            tx.execute("DELETE FROM workshop_experience WHERE device=?",[id])?;
            for (name,version,wins,losses,spent) in &snapshot.experience{
                tx.execute("INSERT INTO workshop_experience VALUES(?,?,?,?,?,?)",params![id,name,version,wins,losses,spent.max(&0)])?;
            }
            knowledge::replace(tx,group,&self.member,&snapshot.knowledge)?;
            snapshot.records.retain(|key,r|shares(key,&self.member) && (!key.starts_with("project/") || r.author==*id));
            records(tx,group,snapshot.records)?;
            participation::import_activity(tx, group, id, &snapshot.activity)?;
            for (seq,at,body) in snapshot.messages {
                if tx.query_row("SELECT EXISTS(SELECT 1 FROM workshop_chat WHERE workshop=? AND peer=? AND seq=?)",params![group.workshop,id,seq],|r|r.get::<_,bool>(0))? {continue}
                let mut message:Value=serde_json::from_str(&body)?;
                let reply=if let Some(reply)=message["reply_to"].as_i64(){
                    tx.query_row("SELECT local_seq FROM workshop_chat WHERE workshop=? AND peer=? AND seq=?",params![group.workshop,id,reply],|r|r.get::<_,i64>(0)).optional()?
                }else{None};
                message["reply_to"]=json!(reply);
                message["source_device"]=json!(id);
                tx.execute("INSERT INTO events(kind,subject,body,at) VALUES('chat.message',?,?,?)",params![format!("workshop:{id}:{seq}"),message.to_string(),at])?;
                tx.execute("INSERT INTO workshop_chat VALUES(?,?,?,?)",params![group.workshop,id,seq,tx.last_insert_rowid()])?;
            }
            if let Some(body)=body{
                tx.execute("INSERT INTO workshop_mirrors VALUES(?,?,?,?) ON CONFLICT(workshop,peer) DO UPDATE SET version=excluded.version,body=excluded.body",params![group.workshop,id,snapshot.version,body])?;
            }
            Ok(())
        })?;
        for cp in snapshot.checkpoints {
            if let Err(e) = checkpoints::claim(store, group, &self.member, cp) {
                eprintln!("Workshop resume: {e}");
            }
        }
        for offer in &snapshot.offers {
            if let Err(err) = participation::claim(store, group, &self.member, offer) {
                eprintln!("Workshop claim: {err}");
            }
        }
        let mut mirror = self.mirror.write().unwrap();
        if let Some(board) = snapshot.board {
            mirror.replace(snapshot.version, board);
        }
        mirror.capabilities = snapshot.capabilities;
        mirror.last_seen = now();
        Ok(())
    }
}

// Allocate in canonical order, including offline mirrors. The UUID remains
// authoritative. Keep every non-conflicting legacy number and allocate
// collisions from a separate range so they never displace another member.
fn number_members(agents: &mut [Value]) {
    let mut ids: Vec<_> = agents
        .iter()
        .filter_map(|a| {
            a["agent_id"]
                .as_str()
                .or_else(|| a["instance_id"].as_str())
                .map(str::to_owned)
        })
        .collect();
    ids.sort();
    ids.dedup();
    let mut assigned = HashMap::new();
    let mut used = std::collections::HashSet::new();
    for id in ids {
        let tag = digest(&json!(id));
        let mut number = 1 + u32::from_str_radix(&tag[..6], 16).unwrap() % 99999;
        if !used.insert(number) {
            number = 100000 + u32::from_str_radix(&tag[6..14], 16).unwrap() % 900000;
            while !used.insert(number) {
                number += 1;
            }
        }
        assigned.insert(id, number);
    }
    for agent in agents {
        if let Some(n) = agent["agent_id"]
            .as_str()
            .or_else(|| agent["instance_id"].as_str())
            .and_then(|id| assigned.get(id))
        {
            agent["number"] = json!(n);
        }
    }
}

impl Group {
    // Pool entries are ants. A runtime contributes a roster and a connectivity
    // observation, never a participant of its own. Keep disconnected ants
    // visible but unavailable, including after restoring a cached mirror.
    pub(super) fn pool(&self, mut local: Value) -> Value {
        let mut ants = std::collections::BTreeMap::new();
        let mut missing = Vec::new();
        let mut add = |pool: &Value, host: &str, online: bool| {
            let Some(rows) = pool["peers"].as_array() else {
                missing.push(host.to_owned());
                return;
            };
            for row in rows {
                let Some(agent) = row["agent_id"]
                    .as_str()
                    .or_else(|| row["instance_id"].as_str())
                else {
                    continue;
                };
                let mut item = row.clone();
                item["agent_id"] = json!(agent);
                item["runtime"] = json!(host);
                item["online"] = json!(online);
                item["available"] =
                    json!(online && pool["enabled"] == true && row["state"] == "ready");
                let rank = (online, row["state"] == "busy", host.to_owned());
                let entry = ants
                    .entry(agent.to_owned())
                    .or_insert_with(|| (rank.clone(), item.clone()));
                if entry.0 < rank {
                    *entry = (rank, item);
                }
            }
        };
        add(&local, &self.device, true);
        for p in &self.peers {
            let online = p.online();
            add(
                &p.mirror.read().unwrap().board["swarm_pool"],
                &p.member.id,
                online,
            );
        }
        let mut items = ants.into_values().map(|(_, v)| v).collect::<Vec<_>>();
        number_members(&mut items);
        local["workshop_id"] = json!(self.workshop);
        local["available"] = json!(items.iter().filter(|a| a["available"] == true).count());
        local["missing_rosters"] = json!(missing);
        local["peers"] = Value::Array(items);
        local
    }

    pub(super) fn merge(&self, board: &mut Value) {
        let mut devices = vec![];
        let mut seen = std::collections::HashSet::new();
        if let Some(tasks) = board["tasks"].as_array_mut() {
            for t in tasks {
                t["source_device"] = json!(self.device);
                seen.insert(t["id"].clone());
            }
        }
        for p in &self.peers {
            let online = p.online();
            let m = p.mirror.read().unwrap();
            devices.push(
                json!({"id":p.member.id,"name":p.member.name,"online":online,"version":m.version,"capabilities":m.capabilities}),
            );
            if let (Some(all), Some(tasks)) =
                (board["tasks"].as_array_mut(), m.board["tasks"].as_array())
            {
                for task in tasks {
                    if !seen.insert(task["id"].clone()) {
                        continue;
                    }
                    let mut task = task.clone();
                    task["source_device"] = json!(p.member.id);
                    all.push(task);
                }
            }
            if let (Some(all), Some(agents)) =
                (board["agents"].as_array_mut(), m.board["agents"].as_array())
            {
                all.extend_from_slice(agents)
            }
            for key in ["roots_total", "roots_included"] {
                board[key] =
                    json!(board[key].as_u64().unwrap_or(0) + m.board[key].as_u64().unwrap_or(0));
            }
            if m.board["history_truncated"] == true {
                board["history_truncated"] = json!(true)
            }
        }
        if let Some(tasks) = board["tasks"].as_array_mut() {
            tasks.sort_by_key(|t| std::cmp::Reverse(t["created_at"].as_i64()));
        }
        if let Some(agents) = board["agents"].as_array_mut() {
            number_members(agents);
        }
        participation::project(self, board);
        board["workshop_protocol"] = json!(2);
        board["attachment_routing"] = json!(true);
        board["workshop_id"] = json!(self.workshop);
        board["device_id"] = json!(self.device);
        board["peers"] = json!(devices);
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
            ant3_domain::id_suffix(artifact, "fileartifact_")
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
        ant3_platform::board::MAX_ATTACHMENT_BYTES
            + ant3_domain::limits::TASK_MULTIPART_OVERHEAD_BYTES
    } else {
        ant3_domain::limits::HTTP_JSON_BYTES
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
                if matches!(field.name(), Some("task" | "interaction")) {
                    let live = field.name() == Some("interaction");
                    if let Ok(data) = field.bytes().await
                        && let Ok(v) = serde_json::from_slice::<Value>(&data)
                    {
                        id = v[if live { "task_id" } else { "continue_task_id" }]
                            .as_str()
                            .or_else(|| {
                                ant3_domain::board::task_reference(v["instructions"].as_str()?)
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
                    ant3_domain::board::task_reference(v["instructions"].as_str()?).map(|x| x.0)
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
            || config.peers[..i].iter().any(|p| {
                p.id == m.id
                    || p.addr.ip() == m.addr.ip()
                    || p.secret == m.secret
            })
        {
            return Err("Invalid workshop member".into());
        }
    }
    Ok(())
}

pub fn configure_workshop(dir: &std::path::Path, raw: Option<&str>) -> ServerResult<Value> {
    let db = ant3_storage::database::open(dir)?;
    db.execute_batch("CREATE TABLE IF NOT EXISTS workshop_membership(id INTEGER PRIMARY KEY CHECK(id=1),body TEXT NOT NULL)")?;
    if let Some(raw) = raw {
        let config: Config =
            serde_json::from_str(raw).map_err(|_| "Expected workshop configuration on stdin")?;
        validate(&config)?;
        db.execute("INSERT INTO workshop_membership VALUES(1,?) ON CONFLICT(id) DO UPDATE SET body=excluded.body",[raw])?;
        Ok(json!({"workshop":config.workshop,"device":config.device,"peers":config.peers.len()}))
    } else {
        db.execute(
            "DELETE FROM settings WHERE key LIKE 'workshop-ceiling:%'",
            [],
        )?;
        db.execute("DELETE FROM workshop_membership WHERE id=1", [])?;
        Ok(json!({"joined":false}))
    }
}
