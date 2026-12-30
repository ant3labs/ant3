//! Platform-owned cross-device Workshop publication voting, delivery, and recovery orchestration.
//!
//! Server adapts peer HTTP/relay calls and local publication into
//! `WorkshopDispatchTransport`; Platform owns device selection, proposal voting,
//! quorum convergence, local vs remote dispatch routing, settlement, and stale
//! command recovery.

use crate::collaboration::workshop::dispatch::{
    Proposal, Votes, eligible, requirements, roster, validate_proposal,
};
use crate::store::Store;
use ant3_plugin_api::{
    CancellationToken,
    error::{PResult, fault},
    orchestrator::DeviceCandidate,
};
use async_trait::async_trait;
use serde_json::{Value, json};
use std::sync::Arc;
use std::time::Duration;

/// Outcome of publishing a task to either the local device or a remote peer.
pub struct DispatchDelivery {
    pub status: u16,
    pub body: Value,
}

#[async_trait]
pub trait WorkshopDispatchTransport: Send + Sync + 'static {
    fn workshop_id(&self) -> &str;
    fn local_device_id(&self) -> &str;
    fn peer_ids(&self) -> Vec<String>;
    fn local_capabilities(&self) -> PResult<Value>;
    fn online_peer_candidates(&self) -> Vec<DeviceCandidate>;

    /// Request a reservation vote from a specific remote peer. Returns `None` if unreachable.
    async fn reserve_on_peer(&self, peer_id: &str, proposal: &Proposal) -> Option<String>;

    /// Publish the task locally on this device.
    async fn publish_local(&self, key: &str, task: Value) -> PResult<Value>;

    /// Forward the task publication to the winning remote peer.
    async fn publish_remote(&self, peer_id: &str, key: &str, task: Value)
        -> PResult<DispatchDelivery>;
}

fn all_members<T: WorkshopDispatchTransport + ?Sized>(transport: &T) -> Vec<String> {
    let mut ids = transport.peer_ids();
    ids.push(transport.local_device_id().to_owned());
    ids
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or_default()
}

pub fn reserve_proposal(
    store: &Store,
    workshop_id: &str,
    members: &[String],
    proposal: &Proposal,
) -> PResult<String> {
    validate_proposal(proposal, workshop_id, members)?;
    let command = store.reserve_workshop_command(
        &proposal.workshop,
        &proposal.key,
        &proposal.fingerprint,
        &proposal.device,
        &serde_json::to_string(proposal)?,
        now_ms(),
    )?;
    if command.fingerprint != proposal.fingerprint {
        return Err(ant3_storage::error::fault(409, "idempotency_conflict").into());
    }
    Ok(command.owner)
}

pub fn select_execution_device<T: WorkshopDispatchTransport + ?Sized>(
    store: &Store,
    transport: &T,
    req: &Value,
    key: &str,
) -> PResult<String> {
    let mut candidates = vec![DeviceCandidate {
        device_id: transport.local_device_id().to_owned(),
        capabilities: transport.local_capabilities()?,
    }];
    candidates.extend(transport.online_peer_candidates());
    let orchestrator = store.core_preset_router(key)?;
    orchestrator
        .select_device(&candidates, req, key)
        .ok_or_else(|| fault(503, "workshop_capability_unavailable"))
}

pub fn build_automatic_proposal<T: WorkshopDispatchTransport + ?Sized>(
    store: &Store,
    transport: &T,
    key: String,
    raw_requirements: Value,
    task: Value,
) -> PResult<Proposal> {
    let req = requirements(raw_requirements)?;
    // A retry must honor the durable owner even while its capabilities are stale.
    let existing = store.workshop_command_owner(transport.workshop_id(), &key)?;
    let device = match existing {
        Some(id) => id,
        None => select_execution_device(store, transport, &req, &key)?,
    };
    let fingerprint = ant3_plugin_api::workspace::digest(json!([&task, &req]).to_string());
    Ok(Proposal {
        workshop: transport.workshop_id().to_owned(),
        members: roster(&all_members(transport)),
        key,
        device,
        fingerprint,
        requirements: req,
        task,
    })
}

pub async fn deliver_proposal<T: WorkshopDispatchTransport>(
    store: &Store,
    transport: Arc<T>,
    proposal: &Proposal,
) -> PResult<DispatchDelivery> {
    let own = reserve_proposal(store, transport.workshop_id(), &all_members(transport.as_ref()), proposal)?;
    let peers = transport.peer_ids();
    let mut votes = Votes::new(peers.len(), own.clone());
    let mut calls = tokio::task::JoinSet::new();
    for peer_id in peers {
        let transport = transport.clone();
        let proposal = proposal.clone();
        calls.spawn(async move { transport.reserve_on_peer(&peer_id, &proposal).await });
    }
    let mut chosen = own;
    while let Some(joined) = calls.join_next().await {
        if let Ok(Some(owner)) = joined
            && votes.record(&owner)
        {
            chosen = owner;
            break;
        }
    }
    calls.abort_all();
    if !votes.has_quorum(&chosen) {
        return Err(fault(503, "workshop_waiting_for_quorum"));
    }
    let delivery = if chosen == transport.local_device_id() {
        if !eligible(&transport.local_capabilities()?, &proposal.requirements) {
            return Err(fault(503, "workshop_capability_unavailable"));
        }
        let body = transport
            .publish_local(&proposal.key, proposal.task.clone())
            .await?;
        DispatchDelivery { status: 200, body }
    } else {
        let reply = transport
            .publish_remote(&chosen, &proposal.key, proposal.task.clone())
            .await?;
        if reply.body["error"]["code"] == "core_plugin_disabled" {
            return Err(fault(409, "core_plugin_disabled"));
        }
        reply
    };
    if (200..300).contains(&delivery.status) || (400..500).contains(&delivery.status) {
        store.finish_workshop_command(
            &proposal.workshop,
            &proposal.key,
            &proposal.fingerprint,
            delivery.status,
        )?;
    }
    Ok(delivery)
}

pub fn spawn_dispatch_recovery<T: WorkshopDispatchTransport>(
    store: Store,
    transport: Arc<T>,
    stop: CancellationToken,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let work = async {
            loop {
                tokio::time::sleep(Duration::from_secs(8)).await;
                let Ok(Some(_core)) = store.begin_core_operation() else {
                    continue;
                };
                let rows = store
                    .stale_workshop_commands(transport.workshop_id(), now_ms() - 15_000, 8)
                    .unwrap_or_default();
                for row in rows {
                    if let Ok(proposal) = serde_json::from_str::<Proposal>(&row) {
                        let _ =
                            store.touch_workshop_command(&proposal.workshop, &proposal.key, now_ms());
                        match deliver_proposal(&store, transport.clone(), &proposal).await {
                            Err(err)
                                if (400..500).contains(&err.0) && err.1 != "core_plugin_disabled" =>
                            {
                                let _ = store.finish_workshop_command(
                                    &proposal.workshop,
                                    &proposal.key,
                                    &proposal.fingerprint,
                                    err.0,
                                );
                            }
                            _ => {}
                        }
                    }
                }
            }
        };
        tokio::select! {
            _ = stop.cancelled() => {},
            _ = work => {},
        }
    })
}
