//! Typed transport contract for device routes. Dropping returned handles closes
//! the corresponding local forwarding connection or outbound relay.

use crate::Result;
use async_trait::async_trait;
use tokio::runtime::Handle;

pub trait TransportConnection: Send {
    fn endpoint(&self) -> &str;
    fn running(&mut self) -> bool;
}

pub trait TransportRelay: Send + Sync {}

#[async_trait]
pub trait TransportProvider: Send + Sync {
    fn scheme(&self) -> &str;
    async fn connect(&self, address: &str) -> Result<Box<dyn TransportConnection>>;
    fn relay(
        &self,
        address: &str,
        local_port: u16,
        runtime: &Handle,
    ) -> Result<Box<dyn TransportRelay>>;
}
