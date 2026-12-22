//! Device pairing, route proofs and client connection protocols.
mod limits;

mod client;
mod device;
pub mod discovery;
mod routes;
mod ssh_route;

pub use client::{Connector, RouteCatalogStore};
pub use device::device_kind;
pub use discovery::RouteCatalog;
pub use routes::{Invitation, Route, Routes, normalize_endpoint, private_ip};
pub use ssh_route::SshRoute;

pub const WORKER_PERMISSION: u8 = 4;
pub const WORKER_ID_HEADER: &str = "x-ant3-worker-id";
pub const WORKER_PATH: &str = "/api/v1/workers/run";

pub const PREFIX: &str = "/ant3-share";
pub const DEVICE_TYPE_HEADER: &str = "x-ant3-device-type";

#[derive(serde::Serialize, serde::Deserialize)]
pub struct Identity {
    pub host_id: String,
}

#[derive(serde::Serialize, serde::Deserialize)]
pub struct PairRequest {
    pub code: String,
    pub name: String,
    #[serde(default)]
    pub device_type: Option<String>,
    #[serde(default)]
    pub host_id: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub worker_only: bool,
}

#[derive(serde::Serialize, serde::Deserialize)]
pub struct PairResponse {
    pub token: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub route_catalog: Option<RouteCatalog>,
    #[serde(default)]
    pub permissions: u8,
}

pub fn valid_secret(secret: &str) -> bool {
    secret.len() == 64 && secret.bytes().all(|byte| byte.is_ascii_hexdigit())
}
