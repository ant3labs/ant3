//! Host composition of the official device transport plugins.
use ant3_plugin_api::transport::{TransportProvider, TransportRelay};
use anyhow::{Result, anyhow};
use std::sync::Arc;
use tokio::runtime::Handle;

pub fn transport_providers() -> Result<Vec<Arc<dyn TransportProvider>>> {
    ant3_platform::worker_runtime::transport_providers().map_err(|error| anyhow!(error.1))
}

pub(super) fn start_relay(
    providers: &[Arc<dyn TransportProvider>],
    address: &str,
    port: u16,
    runtime: &Handle,
) -> Result<Box<dyn TransportRelay>> {
    let (scheme, _) = address
        .split_once("://")
        .ok_or_else(|| anyhow!("invalid relay address"))?;
    let provider = providers
        .iter()
        .find(|provider| provider.scheme() == scheme)
        .ok_or_else(|| anyhow!("no enabled transport provider for {scheme}"))?;
    provider
        .relay(address, port, runtime)
        .map_err(|error| anyhow!(error))
}
