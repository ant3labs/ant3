//! Local control-plane preview around the independent Ant³ runtime.
pub mod collaboration;
pub mod colony_environment;
pub mod colony_knowledge;
pub mod control;
pub mod core_host;
pub mod domain;
pub mod imported_history;
pub mod language;
pub mod learning;
pub use ant3_domain::limits;
pub use ant3_models as models;
pub mod scheduling;
pub mod settings;
pub mod sources;
pub mod storage;
pub mod workspaces;

// Preserve existing module paths while implementations move behind their boundaries.
pub use collaboration::messaging;
pub use control::{fleets, lifecycle, organization, presets};
pub use scheduling::{audit, board, decision, direct, division, energy, notes, routing, selfselect, traces};
pub use storage::sqlite as store;
