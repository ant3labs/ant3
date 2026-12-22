//! Budget-as-energy: the swarm's selection pressure.
//!
//! Every root task carries a finite energy pool. Dispatching work reserves
//! energy atomically; settlement bills actual model usage (unknown usage is
//! billed conservatively at the reservation). Verified success refunds
//! energy — efficient paths earn their budget back, wasteful paths starve
//! and are culled from offering. This turns accounting into an emergence
//! mechanism: strategies that convert energy into accepted results survive.
use ant3_plugin_api::error::{PResult, fault};

/// Refund on independent-audit acceptance: verified success earns energy.
pub use crate::limits::ENERGY_ACCEPT_REFUND;
/// Refund on plain completion of a child contribution.
pub use crate::limits::ENERGY_COMPLETE_REFUND;
/// Default root energy when the publisher does not specify one.
pub use crate::limits::ENERGY_DEFAULT;
pub use crate::limits::ENERGY_MAX;
/// Reservation per dispatched Run (worker or auditor).
pub use crate::limits::ENERGY_RESERVE;
/// Conservative bill when the provider reports no usage.
pub use crate::limits::ENERGY_UNKNOWN_COST;
/// Validate a publisher-supplied energy budget.
pub fn validate_budget(budget: i64) -> PResult<()> {
    if !(ENERGY_RESERVE..=ENERGY_MAX).contains(&budget) {
        return Err(fault(400, "invalid_energy_budget"));
    }
    Ok(())
}
