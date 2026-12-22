use super::{PluginGrant, PluginHost};
use ant3_plugin_api::{
    Plugin, PluginKind, Result,
    transport::{TransportConnection, TransportProvider, TransportRelay},
};
use std::sync::Arc;
use tokio::runtime::Handle;

impl PluginHost {
    pub fn authorize_transport(
        &self,
        grant: &PluginGrant,
        id: &str,
    ) -> Result<Arc<dyn TransportProvider>> {
        let plugin = self.authorized_plugin(grant, id)?;
        if plugin.plugin.manifest().kind != PluginKind::Connector || !grant.capabilities.is_empty()
        {
            return Err("plugin_transport_permission_denied".into());
        }
        plugin
            .plugin
            .transport_provider()
            .ok_or_else(|| "plugin_transport_missing".into())
    }
}

/// Owns the plugin host for a device connection outside a Worker Run.
pub struct HostedTransport {
    _host: PluginHost,
    provider: Arc<dyn TransportProvider>,
}

impl HostedTransport {
    pub fn new(plugin: Arc<dyn Plugin>, scope: &str) -> Result<Self> {
        let id = plugin.manifest().id.clone();
        let mut host = PluginHost::default();
        host.register(plugin)?;
        host.start(&id)?;
        let grant = PluginGrant::for_run(scope).plugin(&id);
        let provider = host.authorize_transport(&grant, &id)?;
        Ok(Self {
            _host: host,
            provider,
        })
    }
}

#[async_trait::async_trait]
impl TransportProvider for HostedTransport {
    fn scheme(&self) -> &str {
        self.provider.scheme()
    }

    async fn connect(&self, address: &str) -> Result<Box<dyn TransportConnection>> {
        self.provider.connect(address).await
    }

    fn relay(
        &self,
        address: &str,
        local_port: u16,
        runtime: &Handle,
    ) -> Result<Box<dyn TransportRelay>> {
        self.provider.relay(address, local_port, runtime)
    }
}
