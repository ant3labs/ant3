//! Each new automatic publication is pinned to one execution device by a majority.
//! A replacement coordinator can deliver the same request using the same idempotency key.
use super::*;
use futures_util::{StreamExt, stream::FuturesUnordered};

pub(super) use ant3_platform::collaboration::workshop::dispatch::Proposal;
use ant3_platform::collaboration::workshop::dispatch::{Votes, eligible};
use ant3_plugin_api::orchestrator::DeviceCandidate;

fn members(group: &Group) -> Vec<String> {
    let mut ids = group
        .peers
        .iter()
        .map(|p| p.member.id.clone())
        .collect::<Vec<_>>();
    ids.push(group.device.clone());
    ids
}

fn roster(group: &Group) -> String {
    ant3_platform::collaboration::workshop::dispatch::roster(&members(group))
}

fn select(group: &Group, app: &App, requirements: &Value, key: &str) -> PResult<String> {
    let mut candidates = vec![DeviceCandidate {
        device_id: group.device.clone(),
        capabilities: capabilities(app)?,
    }];
    for p in &group.peers {
        if p.online() {
            candidates.push(DeviceCandidate {
                device_id: p.member.id.clone(),
                capabilities: p.mirror.read().unwrap().capabilities.clone(),
            });
        }
    }
    let orchestrator = app.store.core_preset_router(key)?;
    orchestrator
        .select_device(&candidates, requirements, key)
        .ok_or_else(|| fault(503, "workshop_capability_unavailable"))
}

fn vote(store: &Store, g: &Group, p: &Proposal) -> PResult<String> {
    ant3_platform::collaboration::workshop::dispatch::validate_proposal(
        p,
        &g.workshop,
        &members(g),
    )?;
    let command = store.reserve_workshop_command(
        &p.workshop,
        &p.key,
        &p.fingerprint,
        &p.device,
        &serde_json::to_string(p)?,
        now(),
    )?;
    if command.fingerprint != p.fingerprint {
        return Err(ant3_storage::error::fault(409, "idempotency_conflict").into());
    }
    Ok(command.owner)
}

pub(super) fn reserve_proposal(
    store: &Store,
    group: &Group,
    proposal: &Proposal,
) -> PResult<String> {
    vote(store, group, proposal)
}

pub(super) async fn reserve(
    State(app): State<App>,
    Extension(group): Extension<Group>,
    Json(p): Json<Proposal>,
) -> PResult<Json<String>> {
    Ok(Json(reserve_proposal(&app.store, &group, &p)?))
}
fn finish(store: &Store, p: &Proposal, status: u16) -> PResult<()> {
    store
        .finish_workshop_command(&p.workshop, &p.key, &p.fingerprint, status)
        .map_err(Into::into)
}

async fn deliver(app: &App, g: &Group, p: &Proposal) -> PResult<Response> {
    let own = vote(&app.store, g, p)?;
    let mut votes = Votes::new(g.peers.len(), own.clone());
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
        if let Some(owner) = value
            && votes.record(&owner)
        {
            chosen = owner;
            break;
        }
    }
    if !votes.has_quorum(&chosen) {
        return Err(fault(503, "workshop_waiting_for_quorum"));
    }
    let response = if chosen == g.device {
        if !eligible(&capabilities(app)?, &p.requirements) {
            return Err(fault(503, "workshop_capability_unavailable"));
        }
        let input =
            serde_json::from_value(p.task.clone()).map_err(|_| fault(400, "invalid_task_input"))?;
        Json(handlers::publish_board(&app.store, &app.contributions, &p.key, input).await?)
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
        if value["error"]["code"] == "core_plugin_disabled" {
            return Err(fault(409, "core_plugin_disabled"));
        }
        (status, Json(value)).into_response()
    };
    if response.status().is_success() || response.status().is_client_error() {
        finish(&app.store, p, response.status().as_u16())?
    }
    Ok(response)
}

pub(super) async fn automatic(
    app: &App,
    g: &Group,
    headers: &HeaderMap,
    mut task: Value,
) -> PResult<Response> {
    let _core = app.store.require_core_operation()?;
    let key = handlers::key(headers)?.to_owned();
    let mut req = task
        .as_object_mut()
        .and_then(|o| o.remove("requirements"))
        .unwrap_or_default();
    let input: handlers::BoardPublication =
        serde_json::from_value(task.clone()).map_err(|_| fault(400, "invalid_task_input"))?;
    let publication = input.request.publication();
    publication.validate()?;
    if input.continue_task_id.is_some() || input.reply_to_instance_id.is_some() {
        return Err(fault(400, "invalid_execution_device"));
    }
    req = ant3_platform::collaboration::workshop::dispatch::requirements(req)?;
    // A retry must honor the durable owner even while its capabilities are stale.
    let existing = app.store.workshop_command_owner(&g.workshop, &key)?;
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

pub(super) async fn recover(app: App, g: Group, stop: ant3_plugin_api::CancellationToken) {
    let work = async {
        loop {
            tokio::time::sleep(Duration::from_secs(8)).await;
            let Ok(Some(_core)) = app.store.begin_core_operation() else {
                continue;
            };
            let rows = app
                .store
                .stale_workshop_commands(&g.workshop, now() - 15000, 8)
                .unwrap_or_default();
            for row in rows {
                if let Ok(p) = serde_json::from_str::<Proposal>(&row) {
                    let _ = app.store.touch_workshop_command(&p.workshop, &p.key, now());
                    match deliver(&app, &g, &p).await {
                        Err(e) if (400..500).contains(&e.0) && e.1 != "core_plugin_disabled" => {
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
