//! Response-threshold division of labor and crowding avoidance.
//!
//! Ant-inspired local rules: a preset's response threshold adapts with
//! experience (success lowers it, definite failure raises it), and a task's
//! stimulus is its trail strength diluted by how many workers already crowd
//! its root. Low-threshold, experienced presets respond to weaker stimuli;
//! crowded branches lose attractiveness so workers spread across the board.
use super::traces::quantize_strength;

/// Base threshold for an inexperienced preset.
pub const THRESHOLD_BASE: f64 = 0.5;
pub const THRESHOLD_MIN: f64 = 0.05;
pub const THRESHOLD_MAX: f64 = 0.95;

/// Adaptive response threshold: each success multiplies by 1/1.25, each
/// definite failure by 1.25, clamped to a sane band. Outcome-unknown Runs
/// are not experience and must not be recorded.
pub fn response_threshold(successes: u32, failures: u32) -> f64 {
    let delta = failures as i32 - successes as i32;
    quantize_strength((THRESHOLD_BASE * 1.25_f64.powi(delta)).clamp(THRESHOLD_MIN, THRESHOLD_MAX))
}

/// Task stimulus: trail strength diluted by crowding. `crowd` is the number
/// of queued/running workers already engaged on the task's root.
pub fn stimulus(strength: f64, crowd: usize) -> f64 {
    quantize_strength(strength.max(0.0) / (1 + crowd) as f64)
}

/// Oscillation suppression: rework chains cool down exponentially and stop
/// at a bounded chain length, handing the task back to human review instead
/// of looping between worker and reviewer forever.
pub use crate::limits::REWORK_CHAIN_LIMIT;
pub use crate::limits::REWORK_COOLDOWN_BASE_MS;
pub use crate::limits::REWORK_COOLDOWN_MAX_MS;

/// Cooldown before a reworked task is offered again: base * 2^(chain-1),
/// capped. Chain counts consecutive changes_requested rounds.
pub fn rework_cooldown_ms(chain: usize) -> i64 {
    if chain == 0 {
        return 0;
    }
    (REWORK_COOLDOWN_BASE_MS * 2_i64.pow((chain as u32).saturating_sub(1).min(8)))
        .min(REWORK_COOLDOWN_MAX_MS)
}

/// Cost-aware threshold: a preset's energy efficiency scales its threshold.
/// efficiency = mean_energy_per_success / ENERGY_RESERVE (clamped 0.25..4).
/// Cheap specialists (efficiency < 1) get lower thresholds and respond to
/// fainter stimuli; expensive presets need stronger evidence of payoff.
pub fn cost_adjusted_threshold(threshold: f64, efficiency: f64) -> f64 {
    let factor = efficiency.clamp(0.25, 4.0);
    quantize_strength((threshold * factor).clamp(THRESHOLD_MIN, THRESHOLD_MAX))
}

/// A preset with this many consecutive failures and no recent success is
/// retired from the wandering pool.
pub use crate::limits::POOR_PRESET_FAILURES;
pub use crate::limits::SELF_SELECT_POOL_DEFAULT;
/// Self-selection mode: idle peers scan the open board and claim work
/// themselves; the control plane keeps only physics (capacity, energy,
/// atomicity). The wandering pool reproduces toward successful presets and
/// starves out wasteful ones — colony composition emerges from experience.
pub use crate::limits::SELF_SELECT_POOL_MAX;

/// Whether an idle peer responds to a task: probability s²/(s²+θ²) drawn
/// against a uniform sample in [0,1). Deterministic given the sample.
pub fn responds(stimulus: f64, threshold: f64, sample: f64) -> bool {
    sample < response_probability(stimulus, threshold)
}

/// Pool reproduction target for a preset: share of the pool proportional to
/// verified successes (Laplace-smoothed so newcomers get a chance), minus
/// presets retired for sustained failure. At least one slot stays open for
/// exploration when any preset is eligible.
pub fn pool_targets(experience: &[(String, u32, u32)], pool_max: usize) -> Vec<(String, usize)> {
    pool_targets_with_limit(experience, pool_max, POOR_PRESET_FAILURES)
}

pub fn pool_targets_with_limit(
    experience: &[(String, u32, u32)],
    pool_max: usize,
    failures: u32,
) -> Vec<(String, usize)> {
    let eligible: Vec<_> = experience
        .iter()
        .filter(|(_, s, f)| !(*f >= failures && *s == 0))
        .collect();
    if eligible.is_empty() || pool_max == 0 {
        return Vec::new();
    }
    let total: f64 = eligible.iter().map(|(_, s, _)| (*s as f64) + 1.0).sum();
    let mut out: Vec<(String, usize)> = eligible
        .iter()
        .map(|(name, s, _)| {
            let share = ((*s as f64) + 1.0) / total * pool_max as f64;
            (name.clone(), share.floor() as usize)
        })
        .collect();
    // Distribute remaining slots by largest fractional remainder.
    let used: usize = out.iter().map(|(_, n)| n).sum();
    let mut remainders: Vec<(usize, f64)> = eligible
        .iter()
        .enumerate()
        .map(|(i, (_, s, _))| {
            let share = ((*s as f64) + 1.0) / total * pool_max as f64;
            (i, share - share.floor())
        })
        .collect();
    remainders.sort_by(|a, b| b.1.total_cmp(&a.1));
    for (i, _) in remainders.into_iter().take(pool_max.saturating_sub(used)) {
        out[i].1 += 1;
    }
    out
}

/// Classic threshold response probability s²/(s²+θ²): monotone in stimulus,
/// anti-monotone in threshold, 0.5 at s=θ. Used as evidence, not authority.
pub fn response_probability(stimulus: f64, threshold: f64) -> f64 {
    let s = stimulus.max(0.0);
    let t = threshold.max(1e-9);
    quantize_strength(s * s / (s * s + t * t))
}

use serde_json::Value;
pub fn provider_unavailable(report: &Value) -> bool {
    use ant3_plugin_api::model::FailureKind;
    let details = &report["error"]["details"];
    if let Some(kind) = FailureKind::from_details(details) {
        return matches!(
            kind,
            FailureKind::Capacity
                | FailureKind::RateLimit
                | FailureKind::Transport
                | FailureKind::Incomplete
                | FailureKind::Authentication
                | FailureKind::Permission
                | FailureKind::Configuration
        );
    }
    if details["provider_error_code"] == "prefill_memory_exceeded" {
        return true;
    }
    match report["error"]["code"].as_str().unwrap_or_default() {
        "provider_network_error"
        | "provider_timeout"
        | "provider_stream_error"
        | "provider_http_401"
        | "provider_http_403"
        | "provider_http_408"
        | "provider_http_429" => true,
        code => code
            .strip_prefix("provider_http_")
            .and_then(|status| status.parse::<u16>().ok())
            .is_some_and(|status| (500..600).contains(&status)),
    }
}

pub fn efficiency(successes: u32, energy_spent: i64, reserve: i64) -> f64 {
    if successes == 0 || energy_spent <= 0 {
        return 1.0;
    }
    (energy_spent as f64 / successes as f64) / reserve.max(1) as f64
}
