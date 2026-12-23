//! Preset experience for response-threshold division of labor.
//!
//! Successes lower a preset's response threshold, definite failures raise it;
//! outcome-unknown and cancelled Runs are not experience. The selector reads
//! these statistics as evidence — the threshold model never grants authority.
use ant3_storage::error::PResult;
use crate::store::Store;
use serde_json::{Value, json};

pub use ant3_plugin_api::orchestrator::algorithms::division::{
    cost_adjusted_threshold, response_probability, response_threshold, stimulus,
};

pub use ant3_plugin_api::orchestrator::algorithms::division::provider_unavailable;

/// Mean energy per success relative to the reservation unit; neutral 1.0
/// until a preset has both successes and recorded spend.
use ant3_plugin_api::orchestrator::algorithms::division::efficiency;

impl Store {
    pub(crate) fn preset_evidence(&self, name: &str, version: &str) -> PResult<Value> {
        let (successes, failures, energy_spent) =
            self.database().experience_stats(name, version)?;
        let base = response_threshold(successes, failures);
        let eff = efficiency(successes, energy_spent, 2_000);
        Ok(json!({
            "successes": successes,
            "failures": failures,
            "energy_spent": energy_spent,
            "energy_per_success": if successes > 0 {
                Some(energy_spent / successes as i64)
            } else {
                None
            },
            "cost_efficiency": ant3_plugin_api::orchestrator::algorithms::traces::quantize_strength(eff),
            "response_threshold": cost_adjusted_threshold(base, eff),
        }))
    }
}

impl Store {
    /// Operator view of preset experience across the swarm.
    pub fn preset_experience(&self) -> PResult<Vec<Value>> {
        let reserve = 2_000;
        let rows = self.database().experience_list()?
                .into_iter()
                .map(|row| {
                    let ant3_storage::repositories::experience::Experience {name,version,successes,failures,energy_spent}=row;
                    let eff = efficiency(successes, energy_spent, reserve);
                    json!({
                        "preset_name": name,
                        "preset_version": version,
                        "successes": successes,
                        "failures": failures,
                        "energy_spent": energy_spent,
                        "cost_efficiency": ant3_plugin_api::orchestrator::algorithms::traces::quantize_strength(eff),
                        "response_threshold": cost_adjusted_threshold(response_threshold(successes, failures), eff),
                    })
                })
                .collect();
        Ok(rows)
    }
}
