//! Board-scoped pheromone traces: bounded deposits, lazy evaporation.
//!
//! Verified events (completion, human acceptance, peer reuse) deposit fixed
//! weights; Agents may add low-bandwidth signals under a per-Run quota.
//! Strength is always evaporated to `now` before reinforcement, so stale
//! trails cannot be amplified by fresh deposits.
use ant3_storage::error::{PResult, fault};
use ant3_storage::now;
use crate::store::Store;
use serde_json::{Value, json};

use ant3_plugin_api::orchestrator::traces::*;
use ant3_plugin_api::orchestrator::algorithms::traces::*;
pub use ant3_plugin_api::orchestrator::traces::TraceInput;


impl Store {
    /// Operator view of a root task's trace field.
    pub fn board_traces(&self, root: &str) -> PResult<Value> {
        let mut entries = self.database().board_trace_entries(root)?;
        let cfg = self.settings_config()?.traces;
        let at = now();
        for entry in &mut entries {
            let strength = entry["strength"].as_f64().unwrap_or_default();
            let updated = entry["updated_at"].as_i64().unwrap_or_default();
            entry["strength"] = json!(effective_strength_with(
                strength,
                updated,
                at,
                cfg.half_life_ms(),
            ));
        }
        entries.sort_by(|a, b| {
            b["strength"]
                .as_f64()
                .unwrap_or_default()
                .total_cmp(&a["strength"].as_f64().unwrap_or_default())
        });
        Ok(json!({
            "root_id": root,
            "traces": entries,
            "half_life_ms": cfg.half_life_ms(),
            "max_strength": cfg.max_strength,
        }))
    }
    /// Agent view, scoped to the Run's root task. Local perception: only
    /// trails at or above `min_strength` are returned; `None` means the
    /// default perception threshold. Pass 0.0 to see everything.
    pub fn read_board_traces(&self, run: &str, min_strength: Option<f64>) -> PResult<Value> {
        let cfg = self.settings_config()?.traces;
        let threshold = min_strength.unwrap_or(cfg.perception_threshold);
        if !(0.0..=cfg.max_strength).contains(&threshold) {
            return Err(fault(400, "invalid_perception_threshold"));
        }
        let scope = self.database().active_board_scope(run)?;
        let at = now();
        let traces = self
            .database()
            .board_trace_entries(scope["root_id"].as_str().unwrap())?
            .into_iter()
            .map(|mut entry| {
                let strength = entry["strength"].as_f64().unwrap_or_default();
                let updated = entry["updated_at"].as_i64().unwrap_or_default();
                entry["strength"] = json!(effective_strength_with(
                    strength,
                    updated,
                    at,
                    cfg.half_life_ms(),
                ));
                entry
            })
            .collect::<Vec<_>>();
        let mut traces = traces;
        traces.sort_by(|a, b| {
            b["strength"]
                .as_f64()
                .unwrap_or_default()
                .total_cmp(&a["strength"].as_f64().unwrap_or_default())
        });
        let mut view = json!({"root_id":scope["root_id"],"traces":traces,"half_life_ms":cfg.half_life_ms(),"max_strength":cfg.max_strength});
        let all = view["traces"].as_array().unwrap().len();
        let visible: Vec<Value> = view["traces"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|t| t["strength"].as_f64().unwrap_or(0.0) >= threshold)
            .cloned()
            .collect();
        view["traces"] = json!(visible);
        view["perception_threshold"] = json!(threshold);
        view["below_threshold"] = json!(all - view["traces"].as_array().unwrap().len());
        Ok(view)
    }
    /// Bounded agent signal deposit with idempotent retries.
    pub fn deposit_board_trace(
        &self,
        run: &str,
        input: &TraceInput,
        key: &str,
    ) -> PResult<Value> {
        input.validate()?;
        if key.is_empty() || key.len() > ant3_plugin_api::identity::COMMAND_KEY_BYTES {
            return Err(fault(400, "invalid_command_key"));
        }
        let scope = self.database().active_board_scope(run)?;
        let root = scope["root_id"].as_str().unwrap_or_default();
        let command_scope = format!("trace:{run}");
        let fingerprint = serde_json::to_string(input)?;
        let current = self.database().trace_view(root, &input.key)?;
        let settings = self.settings_config()?.traces;
        let at = now();
        let (expected, base) = current
            .as_ref()
            .map(|(_, strength, _, _, updated_at)| {
                (
                    Some((*strength, *updated_at)),
                    effective_strength_with(*strength, *updated_at, at, settings.half_life_ms()),
                )
            })
            .unwrap_or((None, 0.0));
        let strength = reinforce_with(base, TRACE_AGENT_AMOUNT, settings.max_strength);
        self.database().deposit_trace_command(
            &ant3_storage::repositories::traces::TraceDepositCommand {
                root,
                run,
                key: &input.key,
                kind: &input.kind,
                amount: TRACE_AGENT_AMOUNT,
                reason: "agent",
                scope: &command_scope,
                command_key: key,
                fingerprint: &fingerprint,
                strength,
                expected,
                max_deposits: TRACE_DEPOSITS_PER_RUN,
                max_traces: TRACES_PER_ROOT,
                at,
            },
        )
    }
}
