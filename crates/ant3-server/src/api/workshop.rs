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

#[test]
fn restarted_mirror_advertises_cached_tasks_without_claiming_liveness() {
    let task = json!({"id":"t","result":{"output":"verified"}});
    let saved = json!({"tasks":[task],"completed_work":[]}).to_string();
    let mut mirror = Mirror::default();
    mirror.replace(9,serde_json::from_str(&saved).unwrap());
    assert_eq!(mirror.hashes["t"],digest(&task));
    assert_eq!(mirror.last_seen,0);
    assert_eq!(mirror.version,9);
    mirror.replace(10,json!({"tasks":[]}));
    assert!(mirror.hashes.is_empty());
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
        json!({"os":std::env::consts::OS,"arch":std::env::consts::ARCH,
        "model":model,"scratch_v1":ant3_worker::Scratch::enabled(store),
        "permissions":permissions,"effective":effective,"cost":cost,"free":ant3_platform::limits::WORKERS.saturating_sub(busy),"folders":folders,
        "xcode":std::path::Path::new("/Applications/Xcode.app/Contents/Developer").exists()}),
    )
}
fn private(addr: SocketAddr) -> bool {
    #[cfg(test)]
    if addr.ip().is_loopback() {
        return true;
    }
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
    let mut stmt = tx.prepare("SELECT key,body FROM workshop_records WHERE workshop=?")?;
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
        UNION ALL SELECT key,json_quote(json_extract(value,'$.instructions')) FROM settings WHERE key LIKE 'preset-configuration:%'
        UNION ALL SELECT 'options/'||substr(key,22),json_object('skills',json_extract(value,'$.skills'),'tools',json_extract(value,'$.tools'),'tool_groups',json_extract(value,'$.tool_groups')) FROM settings WHERE key LIKE 'preset-configuration:%'")?;
    for row in current.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))? {
        let (key, body) = row?;
        let mut value = serde_json::from_str::<Value>(&body)?;
        if key.starts_with("options/")
            && value
                .as_object()
                .is_some_and(|o| o.values().all(Value::is_null))
        {
            value = Value::Null
        }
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
        } else if let Some(preset) = key.strip_prefix("options/") {
            let Some((name, version)) = preset.split_once('@') else {
                continue;
            };
            let Ok(cfg) =
                serde_json::from_value::<ant3_platform::presets::Configuration>(if v.is_null() {
                    json!({})
                } else {
                    v.clone()
                })
            else {
                continue;
            };
            if !ant3_platform::presets::apply_workshop_options(tx, name, version, cfg)? {
                continue;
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
                if field.name() == Some("task") {
                    if let Ok(data) = field.bytes().await
                        && let Ok(v) = serde_json::from_slice::<Value>(&data)
                    {
                        id = v["continue_task_id"]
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
            || (m.addr.ip() == config.bind.ip() && !cfg!(test))
            || m.secret.len() != 64
            || !m.secret.bytes().all(|b| b.is_ascii_hexdigit())
            || config.peers[..i].iter().any(|p| {
                p.id == m.id
                    || (p.addr.ip() == m.addr.ip() && (!cfg!(test) || p.addr == m.addr))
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

#[cfg(test)]
mod tests {
    use super::*;
    fn node(id: &str) -> (Store, Group) {
        let store = Store::memory().unwrap();
        store.transaction(|tx|{
            tx.execute_batch("CREATE TABLE workshop_records(workshop TEXT,key TEXT,body TEXT,PRIMARY KEY(workshop,key));")?;
            Ok(())
        }).unwrap();
        (
            store,
            Group {
                device: id.into(),
                workshop: "personal".into(),
                peers: vec![],
            },
        )
    }
    fn exchange(node: &(Store, Group), from: Records) -> Records {
        node.0.transaction(|tx| records(tx, &node.1, from)).unwrap()
    }
    #[test]
    fn offline_replay_cannot_restore_forgotten_memory() {
        let a = node("a");
        let b = node("b");
        a.0.save_colony_memory("remember").unwrap();
        let stale = exchange(&a, Records::new());
        exchange(&b, stale.clone());
        assert_eq!(b.0.owner_instructions().unwrap()[0].text, "remember");
        b.0.remove_colony_memory("legacy", 1).unwrap();
        let newer = exchange(&b, stale.clone());
        exchange(&a, newer);
        exchange(&a, stale);
        assert!(a.0.owner_instructions().unwrap().is_empty());
    }
    #[test]
    fn independent_edits_converge_and_keep_local_runtime() {
        let a = node("a");
        let b = node("b");
        a.0.save_colony_memory("first").unwrap();
        b.0.save_colony_memory("second").unwrap();
        let first = exchange(&a, Records::new());
        let second = exchange(&b, Records::new());
        assert_eq!(exchange(&a, second), exchange(&b, first));
        assert_eq!(a.0.colony_memory().unwrap(), "second");
        for (node, model) in [(&a, "private-a"), (&b, "private-b")] {
            node.0.transaction(|tx|{
                tx.execute("INSERT INTO presets(name,version,body,created_at) VALUES('test','1','{}',0)",[])?;
                tx.execute("INSERT INTO settings VALUES('preset-configuration:test@1',?,0)",[json!({"model":model,"instructions":(model=="private-a").then_some("test instruction")}).to_string()])?;
                Ok(())
            }).unwrap();
        }
        let revised = exchange(&a, Records::new());
        assert!(
            !serde_json::to_string(&revised)
                .unwrap()
                .contains("private-a")
        );
        exchange(&b, revised);
        let value: String =
            b.0.transaction(|tx| {
                Ok(tx.query_row(
                    "SELECT value FROM settings WHERE key='preset-configuration:test@1'",
                    [],
                    |r| r.get(0),
                )?)
            })
            .unwrap();
        assert!(value.contains("private-b") && value.contains("test instruction"));
    }
    #[test]
    fn preference_recall_and_scoped_lessons_survive_replication() {
        let a = node("a");
        let b = node("b");
        a.0.transaction(|tx|{
            tx.execute("INSERT INTO learned_memory(id,kind,scope,name,text,source_run,evidence,observed_at) VALUES('learned-1','user','*','language','concise','r','request:0',1),('learned-2','procedure','sample','test','cargo test','r','receipt:0',1)",[])?;
            Ok(())
        }).unwrap();
        let data = exchange(&a, Records::new());
        let mut m = Member {
            id: "a".into(),
            name: "A".into(),
            secret: String::new(),
            addr: "100.64.1.1:1234".parse().unwrap(),
            projects: vec![],
        };
        assert!(!shares("project/sample/learned-2", &m));
        m.projects.push("sample".into());
        exchange(
            &b,
            data.into_iter().filter(|(k, _)| shares(k, &m)).collect(),
        );
        assert_eq!(b.0.recall_private("elsewhere").unwrap().len(), 1);
        assert_eq!(b.0.recall_private("sample").unwrap().len(), 2);
    }

    #[test]
    fn shared_policy_and_device_boundaries() {
        let (a, b) = (node("a"), node("b"));
        a.0.update_settings(json!({"review_level":"L2","collaboration":false}))
            .unwrap();
        let records =
            a.0.transaction(|tx| records(tx, &a.1, Records::new()))
                .unwrap();
        assert!(!records.contains_key("policy/ant_permissions"));
        b.0.transaction(|tx| super::records(tx, &b.1, records))
            .unwrap();
        let settings = b.0.settings_config().unwrap();
        assert!(!settings.collaboration);
        assert_eq!(
            settings.review_level,
            ant3_domain::collaboration::ReviewLevel::L2
        );
        use ant3_domain::permissions::*;
        let all = ExecutionPermissions {
            mode: Some(ApprovalMode::FullAccess),
            ..Default::default()
        };
        let restricted = ExecutionPermissions {
            mode: Some(ApprovalMode::Ask),
            shell: false,
            ..Default::default()
        };
        assert_eq!(all.intersect(restricted), restricted);
        assert_eq!(restricted.intersect(all), restricted);
    }

    #[test]
    fn pool_counts_ants_across_hosts_without_duplicate_identities() {
        let (_, mut group) = node("host-a");
        let pool = json!({"enabled":true,"peers":[{"instance_id":"first","state":"ready"},{"instance_id":"second","state":"ready"}]});
        let remote = json!({"enabled":true,"peers":[{"instance_id":"first","state":"busy"},{"instance_id":"third","state":"ready"}]});
        group.peers.push(Peer {
            member: Arc::new(Member {
                id: "host-b".into(),
                name: "b".into(),
                addr: "127.0.0.1:1".parse().unwrap(),
                secret: String::new(),
                projects: vec![],
            }),
            client: reqwest::Client::new(),
            mirror: Arc::new(RwLock::new(Mirror {
                last_seen: now(),
                board: json!({"swarm_pool":remote}),
                ..Default::default()
            })),
        });
        let roster = group.pool(pool.clone());
        assert_eq!(roster["peers"].as_array().unwrap().len(), 3);
        assert_eq!(roster["available"], 2);
        assert_eq!(roster["peers"][0]["state"], "busy");
        group.peers[0].mirror.write().unwrap().last_seen = 0;
        let roster = group.pool(pool);
        assert_eq!(roster["available"], 2);
        assert_eq!(roster["peers"][2]["online"], false);
    }
    #[test]
    fn collision_resolution_is_route_independent() {
        let mut seen = HashMap::new();
        let (a, b) = (0..=99999)
            .find_map(|id| {
                let id = id.to_string();
                let hash = digest(&json!(id));
                seen.insert(
                    u32::from_str_radix(&hash[..6], 16).unwrap() % 99999,
                    id.clone(),
                )
                .map(|prev| (prev, id))
            })
            .unwrap();
        let mut agents = [json!({"instance_id":a}), json!({"instance_id":b})];
        number_members(&mut agents);
        assert_ne!(agents[0]["number"], agents[1]["number"]);
        let mut reverse = agents.clone();
        reverse.reverse();
        number_members(&mut reverse);
        reverse.reverse();
        assert_eq!(agents, reverse);
    }
    #[test]
    fn replicated_tasks_are_not_local_work() {
        let (store, mut group) = node("local");
        let p = Peer {
            member: Arc::new(Member {
                id: "remote".into(),
                addr: "100.64.1.2:7345".parse().unwrap(),
                name: "other".into(),
                secret: "a".repeat(64),
                projects: vec![],
            }),
            client: reqwest::Client::new(),
            mirror: Arc::default(),
        };
        p.mirror.write().unwrap().board =
            json!({"tasks":[{"id":"t","state":"pending"}],"roots_total":1,"roots_included":1});
        group.peers.push(p);
        let mut board = store.board_snapshot().unwrap();
        group.merge(&mut board);
        assert_eq!(board["tasks"][0]["source_device"], "remote");
        assert_eq!(group.owner("t").unwrap().member.name, "other");
        assert!(store.board_pending().unwrap().is_empty());
    }
    #[test]
    fn delivery_pages_keep_old_files_and_source_on_disconnect() {
        let (store, mut group) = node("local");
        let peer = Peer {
            member: Arc::new(Member {
                id: "peer".into(),
                name: "mini".into(),
                secret: String::new(),
                addr: "100.64.1.2:7345".parse().unwrap(),
                projects: vec![],
            }),
            client: reqwest::Client::new(),
            mirror: Arc::default(),
        };
        let files = (0..51)
            .map(|i| json!({"id":format!("file-{i:02}"), "created_at":1}))
            .collect::<Vec<_>>();
        peer.mirror.write().unwrap().board =
            json!({"artifacts":files,"completed_work":[{"id":"old-task","finished_at":0}]});
        group.peers.push(peer);
        let page = group.deliveries(&store, Library::Files, None).unwrap();
        assert_eq!(page["items"].as_array().unwrap().len(), 50);
        assert_eq!(page["items"][0]["source_name"], "mini");
        assert_eq!(page["items"][0]["source_online"], false);
        group.peers[0].mirror.write().unwrap().board["artifacts"]
            .as_array_mut()
            .unwrap()
            .push(json!({"id":"new","created_at":2}));
        let next = group
            .deliveries(&store, Library::Files, page["next_before"].as_i64())
            .unwrap();
        assert_eq!(next["items"].as_array().unwrap().len(), 1);
        assert_eq!(next["items"][0]["id"], "file-50");
        assert!(next["next_before"].is_null());
        assert_eq!(
            group.artifacts(&store).unwrap()["artifacts"][0]["id"],
            "new"
        );
        assert_eq!(group.owner("old-task").unwrap().member.id, "peer");
    }

    #[tokio::test]
    async fn broken_direct_link_syncs_and_publishes_once_via_another_member() -> ServerResult<()> {
        let stores = [Store::memory()?, Store::memory()?, Store::memory()?];
        let devices = [(); 3].map(|_| Uuid::new_v4().to_string());
        let workshop = Uuid::new_v4().to_string();
        let listeners = (0..3)
            .map(|_| std::net::TcpListener::bind("127.0.0.1:0"))
            .collect::<Result<Vec<_>, _>>()?;
        let addrs = listeners
            .iter()
            .map(|l| l.local_addr().unwrap())
            .collect::<Vec<_>>();
        drop(listeners);
        let stop = ant3::CancellationToken::new();
        let _guard = stop.clone().drop_guard();
        let mut groups = vec![];
        for i in 0..3 {
            let peers=(0..3).filter(|j|*j!=i).map(|j|json!({"id":devices[j],"name":"peer","addr":addrs[j],"secret":format!("{:064x}",i+j)})).collect::<Vec<_>>();
            let cfg =
                json!({"workshop":workshop,"device":devices[i],"bind":addrs[i],"peers":peers});
            stores[i].transaction(|tx| {
                tx.execute_batch("CREATE TABLE workshop_membership(id INTEGER,body TEXT);")?;
                tx.execute(
                    "INSERT INTO workshop_membership VALUES(1,?)",
                    [cfg.to_string()],
                )?;
                Ok(())
            })?;
            let app = App {
                store: stores[i].clone(),
                models: Models::from_env(),
                token: "owner".into(),
                cancellations: Default::default(),
            };
            groups.push(start(app, stop.clone(), Default::default())?.unwrap());
        }
        tokio::task::yield_now().await;
        let g = &groups[0];
        g.peers[0].pull(g, &stores[0]).await?;
        let mut dest = g.peers[1].clone();
        dest.member = Arc::new(Member {
            id: devices[2].clone(),
            addr: "127.0.0.1:0".parse()?,
            name: "unreachable".into(),
            secret: dest.member.secret.clone(),
            projects: vec![],
        });
        let missing = relay::artifact(g, &dest, Uuid::new_v4().simple().to_string(), true).await?;
        assert_eq!(missing.status(), StatusCode::NOT_FOUND);
        let publish = || relay::Call::Publish {
            key: "replayed".into(),
            task: json!({"title":"test","instructions":"one","acceptance":"ok"}),
        };
        let (status, task) = relay::call(g, &dest, publish()).await?;
        assert_eq!(status, StatusCode::CREATED);
        assert_eq!(relay::call(g, &dest, publish()).await?.1["id"], task["id"]);
        dest.pull(g, &stores[0]).await?;
        assert_eq!(
            dest.mirror.read().unwrap().board["tasks"][0]["id"],
            task["id"]
        );
        assert_eq!(stores[2].board_pending()?.len(), 1);
        assert!(stores[1].board_pending()?.is_empty());
        Ok(())
    }

    #[tokio::test]
    async fn private_network_delta_and_continuation() -> ServerResult<()> {
        use futures_util::StreamExt as _;
        use std::io::Write as _;
        struct Fixture(std::path::PathBuf);
        impl Drop for Fixture {
            fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); }
        }
        let dir=std::env::temp_dir().join(format!("ant3-relay-{}",Uuid::new_v4()));
        std::fs::create_dir(&dir)?;
        let fixture=Fixture(dir);
        let stores = [Store::open(&fixture.0.join("first.db"))?,Store::open(&fixture.0.join("second.db"))?];
        let devices = [Uuid::new_v4().to_string(), Uuid::new_v4().to_string()];
        let workshop = Uuid::new_v4().to_string();
        let listeners = [
            std::net::TcpListener::bind("127.0.0.1:0")?,
            std::net::TcpListener::bind("127.0.0.1:0")?,
        ];
        let addrs = [listeners[0].local_addr()?, listeners[1].local_addr()?];
        drop(listeners);
        let stop = ant3::CancellationToken::new();
        let _guard = stop.clone().drop_guard();
        let mut groups = Vec::new();
        let mut routers = Vec::new();
        for i in 0..2 {
            let store = stores[i].clone();
            let config = json!({"workshop":workshop,"device":devices[i],"bind":addrs[i],"peers":[{"id":devices[1-i],"name":"peer","addr":addrs[1-i],"secret":"f".repeat(64)}]});
            store.transaction(|tx| {
                tx.execute_batch("CREATE TABLE workshop_membership(id INTEGER,body TEXT);")?;
                tx.execute(
                    "INSERT INTO workshop_membership VALUES(1,?)",
                    [config.to_string()],
                )?;
                Ok(())
            })?;
            let app = App {
                store,
                models: Models::from_env(),
                token: "owner".into(),
                cancellations: Default::default(),
            };
            groups.push(start(app.clone(), stop.clone(), Default::default())?.unwrap());
            routers.push(router(app).layer(Extension(groups[i].clone())));
        }
        let input =
            serde_json::from_value(json!({"title":"test","instructions":"one","acceptance":"ok"}))?;
        let task = stores[0].publish_board_task(&input, "one")?;
        stores[0].post_channel_message("hello", "hello", None)?;
        stores[0].save_colony_memory("origin")?;
        tokio::task::yield_now().await;
        let peer = &groups[1].peers[0];
        peer.pull(&groups[1], &stores[1]).await?;
        assert_eq!(stores[1].colony_memory()?, "origin");
        assert!(stores[1].board_pending()?.is_empty());
        stores[0].publish_board_task(&input, "two")?;
        peer.pull(&groups[1], &stores[1]).await?;
        assert_eq!(
            stores[1].channel_messages(None)?["messages"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
        use tower::ServiceExt;
        let get = |path: &str| {
            Request::builder()
                .uri(path)
                .header("host", "localhost")
                .header("authorization", "Bearer owner")
                .body(Body::empty())
                .unwrap()
        };
        let response = routers[1].clone().oneshot(get("/api/v1/board")).await?;
        let board: Value =
            serde_json::from_slice(&axum::body::to_bytes(response.into_body(), 1000000).await?)?;
        assert_eq!(board["tasks"].as_array().unwrap().len(), 2);
        let path = format!("/api/v1/board/tasks/{}", task["id"].as_str().unwrap());
        assert_eq!(routers[1].clone().oneshot(get(&path)).await?.status(), 200);
        let cancel = Request::builder()
            .method("POST")
            .uri(format!("{path}/cancel"))
            .header("host", "localhost")
            .header("authorization", "Bearer owner")
            .body(Body::empty())
            .unwrap();
        assert_eq!(routers[1].clone().oneshot(cancel).await?.status(), 200);
        assert_eq!(
            stores[0].board_task(task["id"].as_str().unwrap())?["state"],
            "cancelled"
        );
        for _ in 0..2 {
            let publish=Request::builder().method("POST").uri("/api/v1/board/tasks").header("host","localhost").header("content-type","application/json").header("authorization","Bearer owner").header("idempotency-key","routed").body(Body::from(json!({"execution_device":devices[0],"title":"from peer","instructions":"test","acceptance":"ok"}).to_string())).unwrap();
            assert_eq!(routers[1].clone().oneshot(publish).await?.status(), 201);
        }
        assert_eq!(stores[0].board_snapshot()?["roots_total"], 3);
        assert_eq!(stores[1].board_snapshot()?["roots_total"], 0);
        for i in [1, 0] {
            let publish=Request::builder().method("POST").uri("/api/v1/board/tasks").header("host","localhost").header("content-type","application/json").header("authorization","Bearer owner").header("idempotency-key","coordinated").body(Body::from(json!({"execution_device":"auto","title":"quorum","instructions":"test","acceptance":"ok"}).to_string())).unwrap();
            assert_eq!(routers[i].clone().oneshot(publish).await?.status(), 201);
        }
        assert_eq!(
            stores[0].board_snapshot()?["roots_total"].as_u64().unwrap()
                + stores[1].board_snapshot()?["roots_total"].as_u64().unwrap(),
            4
        );
        let request = Request::builder()
            .method("POST")
            .uri("/api/v1/board/tasks")
            .header("host", "localhost")
            .header("content-type", "application/json")
            .header("authorization", "Bearer owner")
            .header("idempotency-key", "literal-command")
            .body(Body::from(
                json!({"title":"literal","instructions":"/all ordinary text","acceptance":"ok"})
                    .to_string(),
            ))?;
        let res = routers[0].clone().oneshot(request).await?;
        assert_eq!(res.status(), StatusCode::CREATED);
        let literal: Value =
            serde_json::from_slice(&axum::body::to_bytes(res.into_body(), 1000000).await?)?;
        assert_eq!(literal["instructions"], "/all ordinary text");
        assert!(literal.get("participants").is_none());
        // Existing participation records from older clients still synchronize.
        let prior: ant3_domain::board::PublishInput = serde_json::from_value(
            json!({"title":"检查本机操作系统","instructions":"检查本机操作系统","acceptance":"ok"}),
        )?;
        for _ in 0..2 {
            stores[0].publish_participation(
                &prior,
                "legacy-participation",
                &workshop,
                &devices[0],
                None,
                &devices,
            )?;
            peer.pull(&groups[1], &stores[1]).await?;
        }
        for db in &stores {
            assert_eq!(
                db.board_snapshot()?["tasks"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter(|t| t["instructions"] == "检查本机操作系统")
                    .count(),
                1
            );
        }
        let root = participation::offers(&stores[0], &groups[0], &devices[1]).unwrap()[0]
            .root
            .clone();
        assert!(
            participation::offers(&stores[1], &groups[1], &devices[0])
                .unwrap()
                .is_empty()
        );
        let response = routers[1].clone().oneshot(get("/api/v1/board")).await?;
        let board: Value =
            serde_json::from_slice(&axum::body::to_bytes(response.into_body(), 1000000).await?)?;
        let roots = board["tasks"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|v| v["root_id"] == root && v["parent_id"].is_null())
            .collect::<Vec<_>>();
        assert_eq!(roots.len(), 1);
        assert_eq!(roots[0]["instructions"], "检查本机操作系统");
        assert_eq!(roots[0]["responses"].as_array().unwrap().len(), 2);
        groups[0].peers[0].pull(&groups[0], &stores[0]).await?;
        stores[0].transaction(|tx|{
            tx.execute("UPDATE board_tasks SET state='completed',result=json_object('output','primary') WHERE id=?",[&root])?;
            Ok(())
        })?;
        let detail = || get(&format!("/api/v1/board/tasks/{root}"));
        let response = routers[0].clone().oneshot(detail()).await?;
        let interim: Value =
            serde_json::from_slice(&axum::body::to_bytes(response.into_body(), 1000000).await?)?;
        assert_eq!(interim["state"], "waiting", "{interim}");
        assert!(interim["result"].is_null());
        for db in &stores {
            db.transaction(|tx|{
                tx.execute("UPDATE board_tasks SET state='completed',result=json_object('output','from local instance') WHERE instructions='检查本机操作系统'",[])?;
                Ok(())
            })?;
        }
        for _ in 0..2 {
            for i in 0..2 {
                participation::settle(&stores[i], &groups[i])?;
            }
            peer.pull(&groups[1], &stores[1]).await?;
        }
        groups[0].peers[0].pull(&groups[0], &stores[0]).await?;
        let response = routers[0].clone().oneshot(detail()).await?;
        let done: Value =
            serde_json::from_slice(&axum::body::to_bytes(response.into_body(), 1000000).await?)?;
        assert_eq!(done["state"], "completed");
        assert_eq!(
            done["result"]["output"]
                .as_str()
                .unwrap()
                .matches("from local instance")
                .count(),
            2
        );
        let replies = stores[1].channel_messages(None)?;
        assert_eq!(
            replies["messages"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|m| m["participation_root"] == root)
                .count(),
            2
        );
        // Transfer a binary publication over the peer connection, drop only
        // the last chunk and verify that a retry reuses the durable prefix.
        let origin = &stores[0];
        origin.publish(ant3_domain::Preset {
            name: "reader".into(),
            version: "1".into(),
            purpose: "Read evidence".into(),
            objective: "Report findings".into(),
            instructions: "Inspect supplied evidence".into(),
            protocol: ant3_domain::Protocol::Demo,
            plugin: None,
        })?;
        let job = origin.publish_board_task(&input, "binary")?;
        let job_id = job["id"].as_str().unwrap();
        origin.provision_board_task(job_id, "reader", "1", "produce binary evidence")?;
        let run = origin.claim()?.unwrap();
        let run_id = run["id"].as_str().unwrap();
        origin.claim_board_task(run_id, job_id)?;
        let blocks = if std::env::var_os("ANT3_TEST_LARGE_ARTIFACT").is_some() {257} else {1};
        let size=blocks*1024*1024+23;
        let path=fixture.0.join("clip.bin");
        let block=|n:usize| {
            let mut data=vec![0xff;if n==blocks {23} else {1024*1024}];
            data[..8].copy_from_slice(&(n as u64).to_le_bytes());
            data
        };
        let mut out=std::fs::File::create_new(&path)?;
        for n in 0..=blocks {out.write_all(&block(n))?;}
        drop(out);
        let reader=std::fs::File::open(path)?;
        let artifact = origin.publish_workspace_reader(
            run_id,
            &ant3_platform::workspaces::PublishInput {
                name: "clip.bin".into(),
                path: Some("clip.bin".into()),
                value: None,
            },
            "clip",
            |_, _| Ok((reader,size as u64)),
        )?;
        let id = artifact["id"].as_str().unwrap();
        peer.pull(&groups[1], &stores[1]).await?;
        for reused in [0, 1024 * 1024, size] {
            let request = Request::builder()
                .method("POST")
                .uri(format!("/api/v1/workshop/artifacts/{id}/preserve"))
                .header("host", "localhost")
                .header("authorization", "Bearer owner")
                .body(Body::empty())?;
            let response = routers[1].clone().oneshot(request).await?;
            let receipt: Value =
                serde_json::from_slice(&axum::body::to_bytes(response.into_body(), 10000).await?)?;
            assert_eq!(receipt["reused_bytes"], reused, "{receipt}");
            if reused == 0 {
                stores[1].transaction(|tx| {
                    tx.execute("DELETE FROM workshop_chunks WHERE offset>0", [])?;
                    Ok(())
                })?;
                assert!(transfers::offline(&stores[1], &groups[1], id).is_none());
            }
        }
        transfers::preserve_next(&stores[1], &groups[1])
            .await
            .unwrap();
        let cached = transfers::offline(&stores[1], &groups[1], id).unwrap();
        let mut stream=cached.into_body().into_data_stream();
        for n in 0..=blocks {
            let got=stream.next().await.unwrap()?;
            assert_eq!(got.len(),block(n).len());
            assert!(got.as_ref()==block(n).as_slice());
        }
        assert!(stream.next().await.is_none());
        let handoff=||Request::builder().method("POST")
            .uri(format!("/api/v1/workshop/artifacts/{id}/handoff"))
            .header("host","localhost").header("authorization","Bearer owner")
            .header("content-type","application/json").header("idempotency-key","relay")
            .body(Body::from(json!(&input).to_string())).unwrap();
        let mut task_id=None;
        for _ in 0..2 {
            let response=routers[1].clone().oneshot(handoff()).await?;
            assert!(response.status().is_success(),"{}",response.status());
            let body:Value=serde_json::from_slice(&axum::body::to_bytes(response.into_body(),65536).await?)?;
            let next=body["id"].as_str().unwrap().to_owned();
            if let Some(old)=task_id.replace(next.clone()) {assert_eq!(old,next);}
        }
        let task_id=task_id.unwrap();
        stores[1].transaction(|tx|{
            let row=tx.query_row("SELECT rowid FROM board_task_attachments WHERE task_id=? AND position=0",[&task_id],|r|r.get::<_,i64>(0))?;
            let blob=tx.blob_open("main","board_task_attachments","content",row,true)?;
            assert_eq!(blob.len(),size);
            for n in 0..=blocks {
                let expected=block(n);
                let mut got=vec![0;expected.len()];
                blob.read_at_exact(&mut got,n*1024*1024)?;
                assert!(got==expected);
            }
            Ok(())
        })?;
        stores[1].cancel_board_task(&task_id)?;
        let pending=transfers::offline(&stores[1], &groups[1], id).unwrap();
        stores[1].transaction(|tx| {
            tx.execute("UPDATE workshop_chunks SET body=zeroblob(length(body)) WHERE offset=1048576", [])?;
            Ok(())
        })?;
        assert!(axum::body::to_bytes(pending.into_body(),size).await.is_err());
        assert!(transfers::offline(&stores[1], &groups[1], id).is_none());
        let repair = Request::builder().method("POST")
            .uri(format!("/api/v1/workshop/artifacts/{id}/preserve"))
            .header("host","localhost").header("authorization","Bearer owner").body(Body::empty())?;
        let response = routers[1].clone().oneshot(repair).await?;
        let report: Value=serde_json::from_slice(&axum::body::to_bytes(response.into_body(),10000).await?)?;
        assert_eq!(report["reused_bytes"], size- (size-1024*1024).min(1024*1024),"{report}");
        assert!(transfers::offline(&stores[1],&groups[1],id).is_some());
        let denied_search = peer
            .request(reqwest::Method::POST, "/knowledge")
            .json(&json!({"project":"private","query":"test"}))
            .send()
            .await?;
        assert_eq!(denied_search.status(), 403);
        let resume = || {
            Request::builder()
                .method("POST")
                .uri(format!("/api/v1/workshop/tasks/{job_id}/resume"))
                .header("host", "localhost")
                .header("content-type", "application/json")
                .header("authorization", "Bearer owner")
                .header("idempotency-key", "resume-test")
                .body(Body::from(
                    json!({"run_id":run_id,"device":devices[1],"task":input}).to_string(),
                ))
                .unwrap()
        };
        assert_eq!(routers[0].clone().oneshot(resume()).await?.status(), 409);
        origin.finish(
            run_id,
            run["instance_id"].as_str().unwrap(),
            "completed",
            json!({"output":"terminal report"}),
        )?;
        origin.reconcile_board()?;
        for _ in 0..2 {
            assert_eq!(routers[0].clone().oneshot(resume()).await?.status(), 200);
            peer.pull(&groups[1], &stores[1]).await?;
        }
        let mut view = stores[1].board_snapshot()?;
        checkpoints::annotate(&stores[1], &groups[1], &mut view).unwrap();
        let resumed = view["tasks"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|t| t["checkpoint_run_id"] == run_id)
            .collect::<Vec<_>>();
        assert_eq!(resumed.len(), 1);
        assert_eq!(resumed[0]["agent_id"], run["instance_id"]);
        assert_eq!(resumed[0]["attachments"][0]["name"], "checkpoint.json");
        // Only timeline metadata goes to the origin. Local pagination and
        // redelivery must work after a client reconnect.
        let second = stores[1].board_snapshot()?["tasks"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["instructions"] == "检查本机操作系统")
            .unwrap()["id"]
            .as_str()
            .unwrap()
            .to_owned();
        stores[1].transaction(|tx| {
            tx.execute(
                "UPDATE board_tasks SET state='pending',result=NULL WHERE id=?",
                [&second],
            )?;
            Ok(())
        })?;
        stores[1].publish(ant3_domain::Preset {
            name: "timeline".into(),
            version: "1".into(),
            purpose: "test".into(),
            objective: "test".into(),
            instructions: "test".into(),
            protocol: ant3_domain::Protocol::Demo,
            plugin: None,
        })?;
        stores[1].provision_board_task(&second, "timeline", "1", "verify timeline")?;
        let worker = stores[1].claim()?.unwrap();
        let worker_id = worker["id"].as_str().unwrap();
        stores[1].claim_board_task(worker_id, &second)?;
        stores[1].record(
            "execution.tool_started",
            worker_id,
            json!({"data":{"id":"item","name":"read","arguments":"not shared"}}),
        )?;
        stores[1].finish(
            worker_id,
            worker["instance_id"].as_str().unwrap(),
            "completed",
            json!({"output":"test"}),
        )?;
        stores[1].reconcile_board()?;
        for _ in 0..2 {
            groups[0].peers[0].pull(&groups[0], &stores[0]).await?;
        }
        let timeline = stores[0].chat_activity(Some(&root), None, None, true)?;
        let entries = timeline["events"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|a| a["task_id"] == second)
            .collect::<Vec<_>>();
        for kind in [
            "board.task_claimed",
            "execution.tool_started",
            "board.task_settled",
        ] {
            assert_eq!(
                entries
                    .iter()
                    .filter(|e| e["kind"] == kind && e["run_id"] == worker_id)
                    .count(),
                1,
                "{entries:?}"
            );
        }
        assert!(!timeline.to_string().contains("not shared"));
        // The agent already owns a board identity before any kernel offers
        // transport. The other kernel can only use this run's scoped tools.
        let leader = stores[1].publish_board_task(&input, "native-split")?;
        let fid = leader["id"].as_str().unwrap();
        stores[1].provision_board_task(fid, "timeline", "1", "plan")?;
        let lead = stores[1].claim()?.unwrap();
        let run = lead["id"].as_str().unwrap();
        stores[1].claim_board_task(run, fid)?;
        let split = stores[1].split_board_task_with_portability(
            run,
            &ant3_domain::board::SplitInput {
                tasks: vec![input.clone()],
            },
            "native",
            &[0],
        )?;
        stores[1].finish(
            run,
            lead["instance_id"].as_str().unwrap(),
            "completed",
            json!({"output":"plan"}),
        )?;
        stores[1].reconcile_board()?;
        let child = split["task_ids"][0].as_str().unwrap();
        let ant = stores[1].provision_board_task(child, "timeline", "1", "independent")?;
        let transport = &groups[0].peers[0];
        let claim = transport.worker(&worker::Operation::Offer).await?;
        assert!(stores[1].evidence_sources()?.iter().any(|s|s["source"]==devices[0]));
        assert_eq!(claim["agent_id"], ant["instance_id"]);
        assert_eq!(claim["root_id"], fid);
        let assignment: worker::Assignment = serde_json::from_value(claim)?;
        let lease = assignment.lease;
        let call = |name: &str, args: Value| worker::Operation::Board {
            lease: lease.clone(),
            call: ant3::Call {
                id: "test".into(),
                name: name.into(),
                arguments: args,
            },
        };
        let traces = call("platform.board.traces", json!({"min_strength":0}));
        assert!(transport.worker(&traces).await.is_err());
        transport
            .worker(&worker::Operation::Start {
                lease: lease.clone(),
            })
            .await?;
        let deposit = call(
            "platform.board.trace",
            json!({"kind":"finding","key":"garden","note":"verified","command_key":"deposit"}),
        );
        transport.worker(&deposit).await?;
        transport.worker(&deposit).await?;
        let note = call("platform.board.note",json!({"key":"evidence","body":"checked",
            "support":["garden"],"expected_revision":0,"command_key":"first"}));
        transport.worker(&note).await?;
        transport.worker(&note).await?;
        let notes = transport.worker(&call("platform.board.notes",json!({}))).await?;
        assert_eq!(notes["content"]["notes"][0]["revision"],1);
        let signals = transport.worker(&traces).await?;
        assert!(
            signals["content"]["traces"]
                .as_array()
                .unwrap()
                .iter()
                .any(|t| t["key"] == "garden" && t["deposits"] == 1),
            "{signals}"
        );
        assert!(transport.worker(&call("bash", json!({}))).await.is_err());
        transport
            .worker(&worker::Operation::Finish {
                lease: lease.clone(),
                outcome: worker::Outcome::Answer {
                    text: "contribution".into(),
                },
            })
            .await?;
        assert!(transport.worker(&traces).await.is_err());
        stores[1].reconcile_board()?;
        assert_eq!(stores[1].board_task(fid)?["state"], "pending");
        assert_eq!(
            stores[1].board_task(fid)?["colony_progress"]["completed"],
            1
        );
        // Only a negotiated workspace offer can consume a tool-bearing leaf.
        for store in &stores {
            store.update_settings(json!({"ant_permissions":{"worker":{"mode":"full_access"}}}))?;
        }
        groups[1].peers[0].pull(&groups[1], &stores[1]).await?;
        let owner=&stores[1];
        let root=owner.publish_board_task(&input,"workspace-root")?;
        let task=root["id"].as_str().unwrap();
        owner.provision_board_task(task,"timeline","1","planning")?;
        let lead=owner.claim()?.unwrap();
        let run=lead["id"].as_str().unwrap();
        owner.claim_board_task(run,task)?;
        let split=owner.split_contributions(run,&ant3_domain::board::SplitInput{tasks:vec![input.clone()]},&[(0,vec!["write".into()])])?;
        owner.finish(run,lead["instance_id"].as_str().unwrap(),"completed",json!({"output":"plan"}))?;
        owner.reconcile_board()?;
        owner.provision_board_task(split["task_ids"][0].as_str().unwrap(),"timeline","1","build")?;
        assert!(transport.worker(&worker::Operation::Offer).await?.is_null());
        let assignment:worker::Assignment=serde_json::from_value(transport.worker(&worker::Operation::OfferWorkspace).await?)?;
        assert_eq!(assignment.required_tools,["write"]);
        let lease=assignment.lease;
        transport.worker(&worker::Operation::Start{lease:lease.clone()}).await?;
        let upload=|digest:String|worker::Operation::PublishFile{lease:lease.clone(),name:"test.bin".into(),data:"AP8=".into(),digest};
        assert!(transport.worker(&upload("bad".into())).await.is_err());
        let file=upload(ant3_platform::workspaces::digest([0,255]));
        let receipt=transport.worker(&file).await?;
        assert_eq!(transport.worker(&file).await?,receipt);
        assert_eq!(owner.workspace_artifact_bytes(receipt["id"].as_str().unwrap())?,[0,255]);
        transport.worker(&worker::Operation::Finish{lease:lease.clone(),outcome:worker::Outcome::Answer{text:"done".into()}}).await?;
        assert!(transport.worker(&file).await.is_err());
        let upload = |device: &str| {
            Request::builder()
                .method("POST")
                .uri("/api/v1/board/tasks/with-attachments")
                .header("host", "localhost")
                .header("authorization", "Bearer owner")
                .header("content-type", "multipart/form-data; boundary=demo")
                .header("idempotency-key", "targeted-upload")
                .header("x-ant3-execution-device", device)
                .body(Body::from(concat!(
                    "--demo\r\nContent-Disposition: form-data; name=\"task\"\r\n\r\n",
                    r#"{"title":"upload","instructions":"inspect","acceptance":"ok"}"#,
                    "\r\n--demo\r\nContent-Disposition: form-data; name=\"attachment\"; filename=\"note.txt\"\r\n",
                    "Content-Type: text/plain\r\n\r\nhello\r\n--demo--\r\n"
                )))
                .unwrap()
        };
        assert_eq!(routers[1].clone().oneshot(upload("missing")).await?.status(), 404);
        let response = routers[1].clone().oneshot(upload(&devices[0])).await?;
        assert_eq!(response.status(), 201);
        let receipt: Value =
            serde_json::from_slice(&axum::body::to_bytes(response.into_body(), 1000000).await?)?;
        let uploaded = receipt["id"].as_str().unwrap();
        assert_eq!(stores[0].board_task(uploaded)?["attachments"][0]["name"], "note.txt");
        assert!(stores[1].board_task(uploaded).is_err());
        let denied = peer
            .client
            .post(format!("http://{}/sync", addrs[0]))
            .send()
            .await?;
        assert_eq!(denied.status(), 401);
        Ok(())
    }
}
