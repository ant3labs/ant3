//! Budget-as-energy: the swarm's selection pressure.
//!
//! Every root task carries a finite energy pool. Dispatching work reserves
//! energy atomically; settlement bills actual model usage (unknown usage is
//! billed conservatively at the reservation). Verified success refunds
//! energy — efficient paths earn their budget back, wasteful paths starve
//! and are culled from offering. This turns accounting into an emergence
//! mechanism: strategies that convert energy into accepted results survive.
use crate::*;

/// Default root energy when the publisher does not specify one.
pub use crate::limits::ENERGY_DEFAULT;
pub use crate::limits::ENERGY_MAX;
/// Reservation per dispatched Run (worker or auditor).
pub use crate::limits::ENERGY_RESERVE;
/// Conservative bill when the provider reports no usage.
pub use crate::limits::ENERGY_UNKNOWN_COST;
/// Refund on independent-audit acceptance: verified success earns energy.
pub use crate::limits::ENERGY_ACCEPT_REFUND;
/// Refund on plain completion of a child contribution.
pub use crate::limits::ENERGY_COMPLETE_REFUND;
/// One energy unit per input or output token. Cache usage is reported
/// separately and does not change the task budget.
pub fn usage_cost(input: u64, output: u64, _cached_input: Option<u64>) -> i64 {
    input.saturating_add(output).min(i64::MAX as u64) as i64
}

/// Validate a publisher-supplied energy budget.
pub fn validate_budget(budget: i64) -> PResult<()> {
    if !(ENERGY_RESERVE..=ENERGY_MAX).contains(&budget) {
        return Err(fault(400, "invalid_energy_budget"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn usage_cost_rounds_up_and_ignores_cached_input() {
        assert_eq!(usage_cost(95, 5, None), 100);
        assert_eq!(usage_cost(96, 5, None), 101);
        assert_eq!(usage_cost(1000, 200, Some(800)), 1200);
        assert_eq!(usage_cost(0, 0, None), 0);
        assert_eq!(usage_cost(10, 0, Some(50)), 10);
    }

    #[test]
    fn budgets_are_bounded() {
        assert!(validate_budget(ENERGY_DEFAULT).is_ok());
        assert!(validate_budget(ENERGY_RESERVE - 1).is_err());
        assert!(validate_budget(ENERGY_MAX + 1).is_err());
    }
}