//! The scoped sharing endpoint and client route contract used by Ant³ hosts.
#[path = "../../ant3-core/src/limits.rs"]
#[allow(dead_code)]
mod limits;

mod client;
pub mod database;
mod discovery;
mod gateway;
mod routes;
mod ssh;
mod store;

pub use client::Connector;
pub use discovery::RouteCatalog;
pub use gateway::Gateway;
pub use routes::{Invitation, Route, Routes, normalize_endpoint};
pub use ssh::OutboundRelay;
pub use store::{AccessEntry, AccessStore, PairingLink};

pub const PREFIX: &str = "/ant3-share";

#[derive(serde::Serialize, serde::Deserialize)]
pub struct Identity {
    pub host_id: String,
}

#[derive(serde::Serialize, serde::Deserialize)]
pub struct PairRequest {
    pub code: String,
    pub name: String,
    #[serde(default)]
    pub host_id: Option<String>,
}

#[derive(serde::Serialize, serde::Deserialize)]
pub struct PairResponse {
    pub token: String,
    #[serde(default)]
    pub permissions: u8,
}

pub fn valid_secret(secret: &str) -> bool {
    secret.len() == 64 && secret.bytes().all(|byte| byte.is_ascii_hexdigit())
}
