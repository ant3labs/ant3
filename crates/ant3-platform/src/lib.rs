//! Local control-plane preview around the independent Ant³ runtime.
pub mod collaboration;
pub mod builtin_manifests;
pub mod colony_environment;
pub mod colony_knowledge;
pub mod contribution_runtime;
pub mod control;
pub mod control_tick;
pub mod diagnostics;
pub mod core_host;
mod plugin_fault;
pub mod imported_history;
pub mod global_budget;
pub mod language;
pub mod learning;
pub mod limits;
mod memory_learning;
pub mod plugin_settings;
pub mod plugin_domains;
pub use ant3_models as models;
pub mod runtime_config;
pub mod scheduling;
pub mod settings;
pub mod sources;
pub mod storage;
mod worker_host;
pub mod worker_runtime;
pub mod workspaces;

// Preserve existing module paths while implementations move behind their boundaries.
pub use collaboration::messaging;
pub use control::{fleets, lifecycle, organization, presets};
pub use scheduling::{
    audit, board, decision, direct, division, energy, notes, routing, selfselect, traces,
};
pub use storage::sqlite as store;

pub mod identity;
