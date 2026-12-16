//! Each new automatic publication is pinned to one execution device by a majority.
//! A replacement coordinator can deliver the same request using the same idempotency key.
use super::*;
use futures_util::{StreamExt, stream::FuturesUnordered};

#[derive(Serialize, Deserialize, Clone)]
pub(super) struct Proposal {
    workshop: String,
    members: String,
    key: String,
    fingerprint: String,
    device: String,
    requirements: Value,
    task: Value,
}

fn roster(group: &Group) -> String {
    let mut ids = group
        .peers
        .iter()
        .map(|p| p.member.id.clone())
        .collect::<Vec<_>>();
    ids.push(group.device.clone());
    ids.sort();
    digest(&json!(ids))
}

fn eligible(c: &Value, requirements: &Value) -> bool {
    if !cfg!(test) && c["model"] != true {
        return false;
    }
    if let Some(os) = requirements["os"].as_str()
        && c["os"] != os
    {
        return false;
    }
    if let Some(arch) = requirements["arch"].as_str()
        && c["arch"] != arch
    {
        return false;
    }
    for tool in ["shell", "workspace_write", "external"] {
        if requirements[tool] == true && c["effective"][tool] != true {
            return false;
        }
    }
    if let Some(limit) = requirements["max_cost"].as_u64()
        && c["cost"].as_u64().is_none_or(|cost| cost > limit)
    {
        return false;
    }
    if requirements["xcode"] == true && c["xcode"] != true {
        return false;
    }
    if let Some(root) = requirements["folder"].as_str() {
        let hash = digest(&json!(root.to_lowercase()));
        if !c["folders"]
            .as_array()
            .is_some_and(|xs| xs.iter().any(|x| x == &hash))
        {
            return false;
        }
    }
    true
}

fn select(group: &Group, app: &App, requirements: &Value, key: &str) -> PResult<String> {
    let local = capabilities(app)?;
    let mut candidates = vec![(group.device.clone(), local)];
    for p in &group.peers {
        if p.online() {
            candidates.push((
                p.member.id.clone(),
                p.mirror.read().unwrap().capabilities.clone(),
            ));
        }
    }
    candidates
        .into_iter()
        .filter(|(_, cap)| eligible(cap, requirements))
        .max_by_key(|(id, cap)| {
            let free = cap["free"].as_u64().unwrap_or(0);
            let affinity = requirements["data_device"].as_str() == Some(id.as_str());
            let cost = cap["cost"].as_u64().unwrap_or(1).max(1);
            (
                free > 0,
                affinity,
                free.saturating_mul(1000) / cost,
                digest(&json!([key, id])),
            )
        })
        .map(|(id, _)| id)
        .ok_or_else(|| fault(503, "workshop_capability_unavailable"))
}

fn vote(store: &Store, g: &Group, p: &Proposal) -> PResult<String> {
    if p.requirements["target"]
        .as_str()
        .is_some_and(|id| id != p.device)
        || p.workshop != g.workshop
        || p.members != roster(g)
        || p.key.is_empty()
        || p.key.len() > ant3_domain::limits::COMMAND_KEY_BYTES
        || (p.device != g.device && !g.peers.iter().any(|m| m.member.id == p.device))
        || p.fingerprint != digest(&json!([p.task, p.requirements]))
    {
        return Err(fault(409, "workshop_membership_changed"));
    }
    Ok(store.transaction(|tx|{
        tx.execute("INSERT OR IGNORE INTO workshop_commands(workshop,key,fingerprint,owner,body,created_at) VALUES(?,?,?,?,?,?)",
            params![p.workshop,p.key,p.fingerprint,p.device,serde_json::to_string(p)?,now()])?;
        let (hash,owner):(String,String)=tx.query_row("SELECT fingerprint,owner FROM workshop_commands WHERE workshop=? AND key=?",params![p.workshop,p.key],|r|Ok((r.get(0)?,r.get(1)?)))?;
        if hash!=p.fingerprint{return Err(ant3_platform::domain::fault(409,"idempotency_conflict"))}
        Ok(owner)
    })?)
}

pub(super) async fn reserve(
    State(app): State<App>,
    Extension(group): Extension<Group>,
    Json(p): Json<Proposal>,
) -> PResult<Json<String>> {
    Ok(Json(vote(&app.store, &group, &p)?))
}
fn finish(store: &Store, p: &Proposal, status: u16) -> PResult<()> {
    store.transaction(|tx|{
        tx.execute("UPDATE workshop_commands SET status=?,body=NULL WHERE workshop=? AND key=? AND fingerprint=?",params![status,p.workshop,p.key,p.fingerprint])?;
        Ok(())
    })?;
    Ok(())
}

async fn deliver(app: &App, g: &Group, p: &Proposal) -> PResult<Response> {
    let mut votes = HashMap::new();
    let quorum = g.peers.len().div_ceil(2) + 1;
    let own = vote(&app.store, g, p)?;
    votes.insert(own.clone(), 1usize);
    let mut calls = FuturesUnordered::new();
    for peer in &g.peers {
        calls.push(async move {
            match peer
                .request(reqwest::Method::POST, "/reserve")
                .timeout(Duration::from_secs(5))
                .json(p)
                .send()
                .await
            {
                Ok(res) => res.error_for_status().ok()?.json::<String>().await.ok(),
                Err(_) => match relay::call(g, peer, relay::Call::Reserve(p.clone()))
                    .await
                    .ok()?
                {
                    (StatusCode::OK, owner) => owner.as_str().map(str::to_owned),
                    _ => None,
                },
            }
        });
    }
    let mut chosen = own;
    while let Some(value) = calls.next().await {
        if let Some(owner) = value {
            let count = votes.entry(owner.clone()).or_default();
            *count += 1;
            if *count >= quorum {
                chosen = owner;
                break;
            }
        }
    }
    if votes[&chosen] < quorum {
        return Err(fault(503, "workshop_waiting_for_quorum"));
    }
    let response = if chosen == g.device {
        if !eligible(&capabilities(app)?, &p.requirements) {
            return Err(fault(503, "workshop_capability_unavailable"));
        }
        let mut headers = HeaderMap::new();
        headers.insert(
            "idempotency-key",
            p.key
                .parse()
                .map_err(|_| fault(400, "invalid_idempotency_key"))?,
        );
        let input =
            serde_json::from_value(p.task.clone()).map_err(|_| fault(400, "invalid_task_input"))?;
        handlers::board_create(State(app.clone()), None, headers, Json(input))
            .await?
            .into_response()
    } else {
        let peer = g
            .peers
            .iter()
            .find(|p| p.member.id == chosen)
            .ok_or_else(|| fault(503, "workshop_source_unreachable"))?;
        let (status, value) = match peer
            .request(reqwest::Method::POST, "/api/v1/board/tasks")
            .header("idempotency-key", &p.key)
            .json(&p.task)
            .send()
            .await
        {
            Ok(reply) => (
                reply.status(),
                reply
                    .json::<Value>()
                    .await
                    .map_err(|_| fault(503, "workshop_response_unavailable"))?,
            ),
            Err(_) => relay::call(
                g,
                peer,
                relay::Call::Publish {
                    key: p.key.clone(),
                    task: p.task.clone(),
                },
            )
            .await
            .map_err(|_| fault(503, "workshop_source_unreachable"))?,
        };
        (status, Json(value)).into_response()
    };
    if response.status().is_success() || response.status().is_client_error() {
        finish(&app.store, p, response.status().as_u16())?
    }
    Ok(response)
}

// Operators can also explicitly select a shared board task with /all.
pub(super) fn per_device(text: &str) -> bool {
    let text = text.trim();
    if text
        .strip_prefix("/all")
        .is_some_and(|tail| tail.starts_with(char::is_whitespace) && !tail.trim().is_empty())
        || participation::legacy_body(text).is_some()
    {
        return true;
    }
    // Only explicit per-device imperatives at the beginning of an operator
    // request. Never infer a broadcast from quoted material or tool output.
    let text = text.strip_prefix("这是接力任务，").unwrap_or(text);
    let text = ["请让", "请", "我意思是", "让", "麻烦"]
        .iter()
        .find_map(|prefix| text.strip_prefix(prefix))
        .unwrap_or(text)
        .trim_start();
    [
        "每台机器",
        "每台设备",
        "每一台设备",
        "每台电脑",
        "所有设备",
        "所有机器",
    ]
    .iter()
    .filter_map(|prefix| text.strip_prefix(prefix))
    .any(|rest| {
        [
            "分别",
            "各自",
            "各执行",
            "都执行",
            "都需要告知",
            "都启动",
            "上的蚂蚁都",
            "上都要启动",
            "上各",
            "上的蚂蚁分别",
        ]
        .iter()
        .any(|x| rest.starts_with(x))
    })
}

pub(super) async fn automatic(
    app: &App,
    g: &Group,
    headers: &HeaderMap,
    mut task: Value,
) -> PResult<Response> {
    let key = handlers::key(headers)?.to_owned();
    let mut req = task
        .as_object_mut()
        .and_then(|o| o.remove("requirements"))
        .unwrap_or_default();
    let input: handlers::BoardPublication =
        serde_json::from_value(task.clone()).map_err(|_| fault(400, "invalid_task_input"))?;
    if !input.task.uses_automatic_title() {
        input.task.validate()?;
    }
    if input.continue_task_id.is_some() || input.reply_to_instance_id.is_some() {
        return Err(fault(400, "invalid_execution_device"));
    }
    if !req.is_null() {
        let map = req
            .as_object()
            .ok_or_else(|| fault(400, "invalid_workshop_requirements"))?;
        for (key, value) in map {
            let valid = match key.as_str() {
                "arch" | "os" | "folder" | "data_device" => {
                    value.as_str().is_some_and(|s| !s.trim().is_empty())
                }
                "xcode" | "shell" | "workspace_write" | "external" => value.is_boolean(),
                "max_cost" => value.as_u64().is_some(),
                _ => false,
            };
            if !valid {
                return Err(fault(400, "invalid_workshop_requirements"));
            }
        }
    }
    if req.is_null() {
        let lower = input.task.instructions.to_lowercase();
        if lower.contains("xcodebuild") || lower.contains("xcode 构建") {
            req = json!({"xcode":true});
        }
        if lower.contains("在 linux 上") || lower.contains("在linux上") {
            req = json!({"os":"linux"});
        }
    }
    // A retry must honor the durable owner even while its capabilities are stale.
    let existing = app.store.transaction(|tx| {
        Ok(tx
            .query_row(
                "SELECT owner FROM workshop_commands WHERE workshop=? AND key=?",
                params![g.workshop, key],
                |r| r.get::<_, String>(0),
            )
            .optional()?)
    })?;
    let device = match existing {
        Some(id) => id,
        None => select(g, app, &req, &key)?,
    };
    let p = Proposal {
        workshop: g.workshop.clone(),
        members: roster(g),
        key,
        device,
        fingerprint: digest(&json!([task, req])),
        requirements: req,
        task,
    };
    deliver(app, g, &p).await
}

pub(super) async fn recover(app: App, g: Group, stop: ant3::CancellationToken) {
    let work = async {
        loop {
            tokio::time::sleep(Duration::from_secs(8)).await;
            let rows=app.store.transaction(|tx|{
                let mut q=tx.prepare("SELECT body FROM workshop_commands WHERE workshop=? AND body IS NOT NULL AND created_at<? ORDER BY created_at LIMIT 8")?;
                Ok(q.query_map(params![g.workshop,now()-15000],|r|r.get::<_,String>(0))?.collect::<Result<Vec<_>,_>>()?)
            }).unwrap_or_default();
            for row in rows {
                if let Ok(p) = serde_json::from_str::<Proposal>(&row) {
                    let _=app.store.transaction(|tx|{
                        tx.execute("UPDATE workshop_commands SET created_at=? WHERE workshop=? AND key=? AND body IS NOT NULL",params![now(),p.workshop,p.key])?;
                        Ok(())
                    });
                    match deliver(&app, &g, &p).await {
                        Err(e) if (400..500).contains(&e.0) => {
                            let _ = finish(&app.store, &p, e.0);
                        }
                        _ => {}
                    }
                }
            }
        }
    };
    tokio::select! {_=stop.cancelled()=>{},_=work=>{}}
}
