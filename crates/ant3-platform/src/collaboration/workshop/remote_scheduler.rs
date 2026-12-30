//! Platform-owned cross-device Workshop remote worker scheduling loop.
//!
//! Server adapts peer HTTP/relay connections into `WorkshopRemotePeer`;
//! Platform decides when to poll peers, enforces local capacity and core-enabled
//! gating, negotiates temporary workspace support, selects the default model,
//! triggers participation settlement, and spawns remote Worker execution.

use crate::store::Store;
use crate::worker_runtime::{
    self, Assignment, Host, Operation, RemoteTransport, WORKER_PROTOCOL_VERSION,
};
use ant3_models::Models;
use ant3_plugin_api::{CancellationToken, runtime::WorkGate};
use async_trait::async_trait;
use serde_json::Value;
use std::sync::Arc;
use std::time::Duration;

#[async_trait]
pub trait WorkshopRemotePeer: Send + Sync + 'static {
    fn online(&self) -> bool;
    fn capabilities_snapshot(&self) -> Value;
    async fn offer_worker(&self, operation: &Operation) -> Result<Value, String>;
    fn remote_transport(&self, temporary_workspace_host: Option<&Host>) -> Box<dyn RemoteTransport>;
}

pub struct RemoteWorkerSchedulerConfig<P, FFree, FSettle> {
    pub store: Store,
    pub worker_host: Host,
    pub models: Models,
    pub gate: WorkGate,
    pub peers: Vec<Arc<P>>,
    pub stop: CancellationToken,
    pub free_capacity: FFree,
    pub settle_participation: FSettle,
}

pub fn spawn_remote_worker_scheduler<P, FFree, FSettle>(
    config: RemoteWorkerSchedulerConfig<P, FFree, FSettle>,
) -> tokio::task::JoinHandle<()>
where
    P: WorkshopRemotePeer,
    FFree: Fn() -> usize + Send + Sync + 'static,
    FSettle: Fn() -> Result<(), String> + Send + Sync + 'static,
{
    tokio::spawn(async move {
        let RemoteWorkerSchedulerConfig {
            store,
            worker_host,
            models,
            gate,
            peers,
            stop,
            free_capacity,
            settle_participation,
        } = config;
        let poll = async {
            let mut running = tokio::task::JoinSet::new();
            loop {
                while running.try_join_next().is_some() {}
                if !store.core_enabled().unwrap_or(false) {
                    tokio::time::sleep(Duration::from_millis(1500)).await;
                    continue;
                }
                let free = free_capacity();
                if let Ok(Some(_core)) = store.begin_core_operation()
                    && let Err(error) = settle_participation()
                {
                    eprintln!("Workshop settlement: {error}");
                }
                for peer in &peers {
                    if !peer.online() || running.len() >= free {
                        continue;
                    }
                    let Ok(Some(core)) = store.begin_core_operation() else {
                        continue;
                    };
                    let Some(model) = store.configured_models(&models).1.default_provider() else {
                        continue;
                    };
                    let Ok(permit) = gate.clone().try_read_owned() else {
                        continue;
                    };
                    let protocol_version = WORKER_PROTOCOL_VERSION;
                    let capabilities = peer.capabilities_snapshot();
                    if capabilities["worker_protocol_version"] != protocol_version {
                        continue;
                    }
                    let peer_tools = serde_json::from_value::<Vec<String>>(
                        capabilities["temporary_workspace_tools"].clone(),
                    )
                    .unwrap_or_default();
                    let remote_workspace = worker_runtime::supports_temporary_workspace(&peer_tools);
                    let local_tools: Vec<String> =
                        worker_runtime::temporary_workspace_tools(&worker_host)
                            .into_iter()
                            .map(str::to_owned)
                            .collect();
                    let temporary_workspace = remote_workspace
                        && worker_runtime::supports_temporary_workspace(&local_tools);
                    let offer = if temporary_workspace {
                        Operation::OfferTemporaryWorkspace {
                            protocol_version,
                            tools: local_tools,
                        }
                    } else {
                        Operation::Offer { protocol_version }
                    };
                    if let Ok(value) = peer.offer_worker(&offer).await
                        && !value.is_null()
                        && let Ok(assignment) = serde_json::from_value::<Assignment>(value)
                    {
                        let peer = peer.clone();
                        let host = temporary_workspace.then(|| worker_host.clone());
                        running.spawn(async move {
                            let _permit = permit;
                            let _core = core;
                            let transport = peer.remote_transport(host.as_ref());
                            if let Err(err) = worker_runtime::execute_remote(
                                transport.as_ref(),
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
        tokio::select! {
            _ = stop.cancelled() => {},
            _ = poll => {},
        }
    })
}
