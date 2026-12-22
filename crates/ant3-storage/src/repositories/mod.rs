//! Typed persistence repositories. Each domain owns its SQL in a separate module.

pub mod types;
pub mod workshop;
pub mod telemetry_export;
pub mod models;
pub mod sources;
pub mod snapshot;
pub mod traces;
pub mod commands;
pub mod energy;
pub mod experience;
pub mod presets;
pub mod direct;
pub mod notes;
pub mod routing;
pub mod runs;
pub mod lifecycle;
pub mod interaction;
pub mod messages;
pub mod schedules;
pub mod audit;
pub mod web_pages;
pub mod board_titles;
pub mod leases;
pub mod board;
pub mod fleets;
pub mod board_transitions;
mod cli;
mod collections;
pub use collections::{SNAPSHOT_COLLECTION, SNAPSHOT_RUNS};
pub mod events;
mod link;
mod remote_worker;
pub mod settings;
pub mod plugin_state;
mod telemetry;

pub use types::{CliServerStatus, PairingAccess, PairingRedemption, TelemetrySettings};

pub mod user_skills;
