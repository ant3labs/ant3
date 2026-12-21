//! Typed persistence repositories. Each domain owns its SQL in a separate module.

pub mod types;
pub mod workshop;
pub mod telemetry_export;
pub mod models;
mod board;
mod cli;
mod collections;
mod events;
mod link;
mod remote_worker;
mod settings;
mod telemetry;

pub use types::{CliServerStatus, PairingAccess, PairingRedemption, TelemetrySettings};
