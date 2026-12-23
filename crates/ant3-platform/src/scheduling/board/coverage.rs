//! Per-goal obligations survive owner handoffs, never a new user request.
//! An opportunity is an obligation even when opened by a peer or an older client.
pub use ant3_plugin_api::orchestrator::protocol::board::{Area, CoverageStatus};

pub(super) use ant3_core::workshop::coverage::compact;
