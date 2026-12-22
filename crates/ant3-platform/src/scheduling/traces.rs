//! Board-scoped pheromone traces: bounded deposits, lazy evaporation.
//!
//! Verified events (completion, human acceptance, peer reuse) deposit fixed
//! weights; Agents may add low-bandwidth signals under a per-Run quota.
//! Strength is always evaporated to `now` before reinforcement, so stale
//! trails cannot be amplified by fresh deposits.
use ant3_storage::error::{PResult, fault};
use ant3_storage::now;
use crate::{
    board::{active_scope, receipt, replay},
    settings::Settings,
    store::{Store, ledger_event},
};
use rusqlite::Transaction;
use serde_json::{Value, json};

use ant3_core::traces::*;
use ant3_core::algorithms::traces::*;
pub use ant3_core::traces::TraceInput;

/// Decay the current strength, then persist the deposit and the new strength atomically.
pub(crate) fn deposit(
    tx: &Transaction<'_>,
    root: &str,
    key: &str,
    kind: &str,
    amount: f64,
    reason: &str,
    source_run: Option<&str>,
) -> PResult<()> {
    apply(tx, root, key, kind, amount, reason, source_run)?;
    Ok(())
}

fn apply(
    tx: &Transaction<'_>,
    root: &str,
    key: &str,
    kind: &str,
    amount: f64,
    reason: &str,
    source_run: Option<&str>,
) -> PResult<bool> {
    let at = now();
    let existing = ant3_storage::repositories::traces::state(tx, root, key)?;
    let cfg = Settings::load(tx)?.traces;
    let base = existing
        .map(|(strength, updated_at)| effective_strength_with(strength, updated_at, at, cfg.half_life_ms()))
        .unwrap_or(0.0);
    let strength = if reason == "failure" {
        penalize(base, -amount)
    } else {
        reinforce_with(base, amount, cfg.max_strength)
    };
    let inserted = ledger_event(
        tx, "board.trace_deposited", root, source_run,
        json!({"key":key,"kind":kind,"amount":amount,"strength":strength,"reason":reason,"source_run_id":source_run}),
        at,
    )?;
    if !inserted {
        return Ok(false);
    }
    ant3_storage::repositories::traces::upsert(tx, root, key, kind, strength, at)?;
    Ok(true)
}

/// Reuse and recruitment are deduplicated by the event store's partial unique index.
fn deposit_once(
    tx: &Transaction<'_>,
    root: &str,
    key: &str,
    run: &str,
    reason: &str,
    amount: f64,
    kind: Option<&str>,
) -> PResult<bool> {
    let kind = match kind {
        Some(kind) => kind.to_owned(),
        None => ant3_storage::repositories::traces::kind(tx, root, key)?,
    };
    apply(tx, root, key, &kind, amount, reason, Some(run))
}

/// Reuse deposit: reading a peer's settled result reinforces that trail once
/// per Run.
pub(crate) fn deposit_reuse_once(
    tx: &Transaction<'_>,
    root: &str,
    key: &str,
    run: &str,
) -> PResult<bool> {
    deposit_once(
        tx,
        root,
        key,
        run,
        "reuse",
        TRACE_REUSE_AMOUNT,
        Some(RESULT_TRACE_KIND),
    )
}

/// Recruitment deposit: a successful Run amplifies the signals it left
/// behind, once per trail per Run.
pub(crate) fn deposit_recruitment_once(
    tx: &Transaction<'_>,
    root: &str,
    key: &str,
    run: &str,
) -> PResult<bool> {
    deposit_once(tx, root, key, run, "recruitment", TRACE_RECRUITMENT_AMOUNT, None)
}

/// Negative feedback: a definite failure penalizes the task's trail so peers
/// and the offering order avoid the dead end. Floors at zero; interrupted
/// (outcome-unknown) Runs must not call this.
pub(crate) fn penalize_failure(
    tx: &Transaction<'_>,
    root: &str,
    key: &str,
    source_run: Option<&str>,
) -> PResult<()> {
    deposit(tx, root, key, RESULT_TRACE_KIND, -TRACE_FAILURE_PENALTY, "failure", source_run)
}

pub(crate) fn trace_view(tx: &Transaction<'_>, root: &str, key: &str) -> PResult<Option<Value>> {
    let row = ant3_storage::repositories::traces::view(tx, root, key)?;
    let half_life = Settings::load(tx)?.traces.half_life_ms();
    Ok(row.map(|(kind, strength, deposits, created_at, updated_at)| {
        json!({
            "key": key,
            "kind": kind,
            "strength": effective_strength_with(strength, updated_at, now(), half_life),
            "raw_strength": strength,
            "deposits": deposits,
            "created_at": created_at,
            "updated_at": updated_at,
        })
    }))
}

pub(crate) fn traces_in(tx: &Transaction<'_>, root: &str) -> PResult<Value> {
    let mut entries = ant3_storage::repositories::traces::list(tx, root)?;
    let at = now();
    let cfg = Settings::load(tx)?.traces;
    for entry in &mut entries {
        let strength = entry["strength"].as_f64().unwrap_or_default();
        let updated = entry["updated_at"].as_i64().unwrap_or_default();
        entry["strength"] = json!(effective_strength_with(strength, updated, at, cfg.half_life_ms()));
    }
    entries.sort_by(|a, b| {
        b["strength"]
            .as_f64()
            .unwrap_or(0.0)
            .total_cmp(&a["strength"].as_f64().unwrap_or(0.0))
    });
    Ok(json!({
        "root_id": root,
        "traces": entries,
        "half_life_ms": cfg.half_life_ms(),
        "max_strength": cfg.max_strength,
    }))
}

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
        let cfg = self.settings_config()?.traces;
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
        self.board_transaction(|tx| {
            let scope = active_scope(tx, run)?;
            let root = scope["root_id"].as_str().unwrap();
            let command_scope = format!("trace:{run}");
            let fingerprint = serde_json::to_string(input)?;
            if let Some(value) = replay(tx, &command_scope, key, &fingerprint)? {
                return Ok(value);
            }
            let used = ant3_storage::repositories::commands::command_count_for_scope_tx(
                tx,
                &format!("board:{command_scope}"),
            )?;
            if used >= TRACE_DEPOSITS_PER_RUN {
                return Err(fault(409, "board_trace_quota"));
            }
            let exists = ant3_storage::repositories::traces::exists(tx, root, &input.key)?;
            if !exists {
                let count = ant3_storage::repositories::traces::count(tx, root)?;
                if count >= TRACES_PER_ROOT {
                    return Err(fault(409, "board_trace_capacity"));
                }
            }
            deposit(
                tx,
                root,
                &input.key,
                &input.kind,
                TRACE_AGENT_AMOUNT,
                "agent",
                Some(run),
            )?;
            let response = trace_view(tx, root, &input.key)?
                .ok_or_else(|| fault(500, "board_trace_missing"))?;
            receipt(tx, &command_scope, key, &fingerprint, response)
        })
    }
}
