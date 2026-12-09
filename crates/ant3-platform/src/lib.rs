//! Local control-plane preview around the independent Ant³ runtime.
pub mod collaboration;
pub mod colony_environment;
pub mod control;
pub mod domain;
pub mod imported_history;
pub use ant3_domain::limits;
pub use ant3_models as models;
pub use ant3_plugins as plugins;
pub mod scheduling;
pub mod settings;
pub mod storage;
pub mod workspaces;

// Preserve existing module paths while implementations move behind their boundaries.
pub use collaboration::messaging;
pub use control::{fleets, lifecycle, organization, presets};
pub use scheduling::{audit, board, decision, division, energy, notes, routing, selfselect, traces};
pub use storage::sqlite as store;
