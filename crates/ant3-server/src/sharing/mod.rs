//! Listener, advertised path and relay lifecycle shared by desktop and CLI hosts.
mod access;
mod catalog;
mod gateway;
mod transports;

pub use access::{AccessEntry, AccessStore, PairingLink};
use ant3_plugin_api::transport::{TransportProvider, TransportRelay};
use anyhow::{Result, ensure};
pub use catalog::StoredRouteCatalog;
pub use gateway::Gateway;
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::Arc;
use tokio::runtime::Handle;
use transports::start_relay;
pub use transports::transport_providers;

pub struct ShareOptions<'a> {
    pub addresses: &'a [SocketAddr],
    pub advertised: &'a [String],
    pub relay: Option<&'a str>,
    /// Keep the primary listener if a newly discovered interface cannot bind.
    pub discovered: bool,
}

pub struct Sharing {
    gateway: Gateway,
    relay: Option<Box<dyn TransportRelay>>,
    transports: Vec<Arc<dyn TransportProvider>>,
    runtime: Handle,
}

impl Sharing {
    pub fn start(
        options: ShareOptions<'_>,
        upstream_port: u16,
        token: String,
        access: AccessStore,
        runtime: &Handle,
    ) -> Result<Self> {
        let initial = if options.discovered {
            options.addresses.get(..1).unwrap_or_default()
        } else {
            options.addresses
        };
        let mut gateway = Gateway::start(initial, upstream_port, token, access, runtime)?;
        if options.discovered
            && let Err(error) = gateway.refresh_listeners(options.addresses)
        {
            eprintln!("{error}");
        }
        gateway.set_advertised_routes(options.advertised)?;
        let transports = transport_providers()?;
        let relay = if let Some(address) = options.relay {
            let loopback = gateway
                .addresses()
                .iter()
                .find(|address| address.ip() == Ipv4Addr::LOCALHOST)
                .ok_or_else(|| anyhow::anyhow!("missing loopback sharing address"))?;
            Some(start_relay(&transports, address, loopback.port(), runtime)?)
        } else {
            None
        };
        Ok(Self {
            gateway,
            relay,
            transports,
            runtime: runtime.clone(),
        })
    }

    pub fn gateway(&self) -> &Gateway {
        &self.gateway
    }

    pub fn relay_configured(&self) -> bool {
        self.relay.is_some()
    }

    pub fn refresh_listeners(&mut self, addresses: &[SocketAddr]) -> Result<()> {
        self.gateway.refresh_listeners(addresses)
    }

    pub fn rebind(
        &mut self,
        addresses: &[SocketAddr],
        advertised: &[String],
        relay_change: Option<Option<&str>>,
    ) -> Result<()> {
        let relay = match relay_change {
            Some(Some(address)) => {
                let port = addresses
                    .iter()
                    .find(|address| address.ip() == Ipv4Addr::LOCALHOST)
                    .map(SocketAddr::port)
                    .ok_or_else(|| anyhow::anyhow!("missing loopback sharing address"))?;
                ensure!(
                    port != 0,
                    "a changed relay requires an explicit loopback port"
                );
                Some(Some(start_relay(
                    &self.transports,
                    address,
                    port,
                    &self.runtime,
                )?))
            }
            Some(None) => Some(None),
            None => None,
        };
        self.gateway
            .rebind_with_advertised_routes(addresses, advertised)?;
        if let Some(relay) = relay {
            self.relay = relay;
        }
        Ok(())
    }
}
