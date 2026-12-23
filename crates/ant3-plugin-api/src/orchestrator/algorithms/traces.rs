//! Pheromone rules and offering order.
use super::super::traces::{TRACE_HALF_LIFE_MS, TRACE_MAX_STRENGTH};
/// Fixed deposit weights. Agents cannot choose amounts; only the platform
/// decides how much a verified event is worth.
pub const TRACE_AGENT_AMOUNT: f64 = 2.0;
pub const TRACE_REUSE_AMOUNT: f64 = 1.0;
pub const TRACE_COMPLETION_AMOUNT: f64 = 4.0;
pub const TRACE_ACCEPTED_AMOUNT: f64 = 12.0;
/// Recruitment: a successful Run amplifies the signals it left behind,
/// recruiting peers toward the paths it actually used.
pub const TRACE_RECRUITMENT_AMOUNT: f64 = 2.0;
/// Negative feedback: definite failure penalizes the path so peers avoid it.
/// Interrupted (outcome-unknown) Runs are not definite failures and deposit
/// nothing.
pub const TRACE_FAILURE_PENALTY: f64 = 4.0;

pub const RESULT_TRACE_KIND: &str = "result";
/// Evaporated strength at `now`. Never negative; clock skew cannot amplify.
/// Quantized to six decimals: pheromone signals are low-bandwidth, and short
/// decimal values round-trip exactly through JSON session storage.
pub fn effective_strength(strength: f64, updated_at: i64, now: i64) -> f64 {
    effective_strength_with(strength, updated_at, now, TRACE_HALF_LIFE_MS)
}

/// Configurable evaporation: `half_life_ms` comes from operator settings.
pub fn effective_strength_with(strength: f64, updated_at: i64, now: i64, half_life_ms: i64) -> f64 {
    let life = half_life_ms.max(1) as f64;
    let age = now.saturating_sub(updated_at).max(0) as f64;
    quantize((strength * 0.5_f64.powf(age / life)).max(0.0))
}

/// Reinforce with saturation. Callers must evaporate the old strength first.
pub fn reinforce(strength: f64, amount: f64) -> f64 {
    reinforce_with(strength, amount, TRACE_MAX_STRENGTH)
}

/// Configurable saturation cap.
pub fn reinforce_with(strength: f64, amount: f64, max_strength: f64) -> f64 {
    quantize((strength + amount).clamp(0.0, max_strength))
}

/// Negative feedback: penalize a failed path, floored at zero.
pub fn penalize(strength: f64, amount: f64) -> f64 {
    quantize((strength - amount).max(0.0))
}

fn quantize(strength: f64) -> f64 {
    (strength * 1e6).round() / 1e6
}

/// Six-decimal quantization shared with other swarm signals (thresholds,
/// probabilities) so they round-trip exactly through JSON session storage.
pub fn quantize_strength(value: f64) -> f64 {
    quantize(value)
}

/// Control-plane task offering order. Entries are `(task_id, strength,
/// created_at)`. Deterministic mode offers stronger trails first with FIFO
/// ties. Exploration mode samples without replacement, proportional to
/// `strength + 1`, so fresh tasks keep a floor probability; the seeded RNG
/// makes runs reproducible.
pub fn offer_order(entries: &[(String, f64, i64)], explore: bool, seed: u64) -> Vec<String> {
    if !explore {
        let mut ordered: Vec<_> = entries.iter().collect();
        ordered.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.2.cmp(&b.2)));
        return ordered.into_iter().map(|e| e.0.clone()).collect();
    }
    let mut state = seed.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut remaining: Vec<_> = entries.iter().collect();
    let mut out = Vec::with_capacity(entries.len());
    while !remaining.is_empty() {
        let total: f64 = remaining.iter().map(|e| e.1.max(0.0) + 1.0).sum();
        // splitmix64: well-mixed even for sequential small seeds.
        state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^= z >> 31;
        let mut pick = (z as f64 / u64::MAX as f64) * total;
        let mut index = remaining.len() - 1;
        for (i, entry) in remaining.iter().enumerate() {
            pick -= entry.1.max(0.0) + 1.0;
            if pick <= 0.0 {
                index = i;
                break;
            }
        }
        out.push(remaining.remove(index).0.clone());
    }
    out
}
