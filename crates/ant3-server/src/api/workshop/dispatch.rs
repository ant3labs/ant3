//! Thin HTTP/relay adapter for cross-device Workshop publication dispatch.
//!
//! Voting, quorum convergence, device selection, delivery settlement, and stale
//! command recovery are owned by `ant3_platform::collaboration::workshop::dispatch_orchestrator`.
use super::*;
use ant3_platform::collaboration::workshop::dispatch_orchestrator::{
    self, DispatchDelivery, WorkshopDispatchTransport,
};
use ant3_plugin_api::{
    error::{PResult as PlatformResult, fault as platform_fault},
    orchestrator::DeviceCandidate,
};

pub(super) use ant3_platform::collaboration::workshop::dispatch::Proposal;

fn members(group: &Group) -> Vec<String> {
    let mut ids = group
        .peers
        .iter()
        .map(|peer| peer.member.id.clone())
        .collect::<Vec<_>>();
    ids.push(group.device.clone());
    ids
}

struct GroupDispatchAdapter {
    app: App,
    group: Group,
}

#[async_trait::async_trait]
impl WorkshopDispatchTransport for GroupDispatchAdapter {
    fn workshop_id(&self) -> &str {
        &self.group.workshop
    }

    fn local_device_id(&self) -> &str {
        &self.group.device
    }

    fn peer_ids(&self) -> Vec<String> {
        self.group
            .peers
            .iter()
            .map(|peer| peer.member.id.clone())
            .collect()
    }

    fn local_capabilities(&self) -> PlatformResult<Value> {
        capabilities(&self.app).map_err(Into::into)
    }

    fn online_peer_candidates(&self) -> Vec<DeviceCandidate> {
        self.group
            .peers
            .iter()
            .filter(|peer| peer.online())
            .map(|peer| DeviceCandidate {
                device_id: peer.member.id.clone(),
                capabilities: peer.mirror.read().unwrap().capabilities.clone(),
            })
            .collect()
    }

    async fn reserve_on_peer(&self, peer_id: &str, proposal: &Proposal) -> Option<String> {
        let peer = self.group.peers.iter().find(|p| p.member.id == peer_id)?;
        match peer
            .request(reqwest::Method::POST, "/reserve")
            .timeout(Duration::from_secs(5))
            .json(proposal)
            .send()
            .await
        {
            Ok(res) => res.error_for_status().ok()?.json::<String>().await.ok(),
            Err(_) => match relay::call(&self.group, peer, relay::Call::Reserve(proposal.clone()))
                .await
                .ok()?
            {
                (StatusCode::OK, owner) => owner.as_str().map(str::to_owned),
                _ => None,
            },
        }
    }

    async fn publish_local(&self, key: &str, task: Value) -> PlatformResult<Value> {
        let input =
            serde_json::from_value(task).map_err(|_| platform_fault(400, "invalid_task_input"))?;
        handlers::publish_board(&self.app.store, &self.app.contributions, key, input)
            .await
            .map_err(|err| platform_fault(err.0, &err.1))
    }

    async fn publish_remote(
        &self,
        peer_id: &str,
        key: &str,
        task: Value,
    ) -> PlatformResult<DispatchDelivery> {
        let peer = self
            .group
            .peers
            .iter()
            .find(|p| p.member.id == peer_id)
            .ok_or_else(|| platform_fault(503, "workshop_source_unreachable"))?;
        let (status, body) = match peer
            .request(reqwest::Method::POST, "/api/v1/board/tasks")
            .header("idempotency-key", key)
            .json(&task)
            .send()
            .await
        {
            Ok(reply) => (
                reply.status(),
                reply
                    .json::<Value>()
                    .await
                    .map_err(|_| platform_fault(503, "workshop_response_unavailable"))?,
            ),
            Err(_) => relay::call(
                &self.group,
                peer,
                relay::Call::Publish {
                    key: key.to_owned(),
                    task,
                },
            )
            .await
            .map_err(|_| platform_fault(503, "workshop_source_unreachable"))?,
        };
        Ok(DispatchDelivery {
            status: status.as_u16(),
            body,
        })
    }
}

pub(super) fn reserve_proposal(
    store: &Store,
    group: &Group,
    proposal: &Proposal,
) -> PResult<String> {
    Ok(dispatch_orchestrator::reserve_proposal(
        store,
        &group.workshop,
        &members(group),
        proposal,
    )?)
}

pub(super) async fn reserve(
    State(app): State<App>,
    Extension(group): Extension<Group>,
    Json(p): Json<Proposal>,
) -> PResult<Json<String>> {
    Ok(Json(reserve_proposal(&app.store, &group, &p)?))
}

pub(super) async fn automatic(
    app: &App,
    g: &Group,
    headers: &HeaderMap,
    mut task: Value,
) -> PResult<Response> {
    let _core = app.store.require_core_operation()?;
    let key = handlers::key(headers)?.to_owned();
    let req = task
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
    let adapter = Arc::new(GroupDispatchAdapter {
        app: app.clone(),
        group: g.clone(),
    });
    let proposal = dispatch_orchestrator::build_automatic_proposal(
        &app.store,
        adapter.as_ref(),
        key,
        req,
        task,
    )?;
    let delivery = dispatch_orchestrator::deliver_proposal(&app.store, adapter, &proposal).await?;
    let status = StatusCode::from_u16(delivery.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    Ok((status, Json(delivery.body)).into_response())
}

pub(super) fn spawn_recovery(app: App, g: Group, stop: ant3_plugin_api::CancellationToken) {
    let store = app.store.clone();
    let adapter = Arc::new(GroupDispatchAdapter { app, group: g });
    dispatch_orchestrator::spawn_dispatch_recovery(store, adapter, stop);
}
