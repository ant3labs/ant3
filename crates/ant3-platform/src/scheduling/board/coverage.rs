//! Per-goal obligations survive owner handoffs, never a new user request.
//! An opportunity is an obligation even when opened by a peer or an older client.
pub use crate::core_host::protocol::board::{Area, CoverageStatus};

pub(super) use crate::core_host::workshop::coverage::compact;
