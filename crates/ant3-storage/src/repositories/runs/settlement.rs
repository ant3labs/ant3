//! Atomic run settlement commands.

use super::state::{finish_context_tx, pause_reason_tx, resume_count_tx, set_waiting_tx};
use crate::PResult;
use ant3_plugin_api::model::{CapacityWait, FailureKind};
use serde_json::{Value, json};

const QUESTION_TIMEOUT_MS: i64 = 15 * 60 * 1000;
const MODEL_RECOVERY_DELAYS_SECONDS: [u64; 5] = [5, 10, 20, 40, 80];

/// Apply the execution report and settle or park the run in one transaction.
///
/// Report interpretation belongs to the run state transition. The caller only
/// supplies the execution outcome and the instance that held the lease.
pub fn finish_run_tx(
    tx: &rusqlite::Transaction<'_>,
    run: &str,
    agent: &str,
    mut state: &str,
    report: Value,
    at: i64,
) -> PResult<()> {
    let (cancelled, resumed, previous) =
        finish_context_tx(tx, run, agent)?.ok_or_else(|| crate::fault(409, "run_not_owned"))?;
    let mut report = if resumed {
        merge_resumed_report(previous.as_deref(), report)?
    } else {
        report
    };
    let pause_reason = pause_reason_tx(tx, run)?;
    let pause_requested = pause_reason.is_some();
    let shutdown_drain = pause_reason.as_deref() == Some("shutdown");
    let soft_pause = pause_reason.as_deref() == Some("budget_soft");
    let checkpoint = report["metadata"]["model_retry_checkpoint"] == true;
    let capacity_checkpoint = checkpoint && report["error"]["code"] == CapacityWait::ERROR_CODE;
    let recovery_kind = checkpoint
        .then(|| FailureKind::from_details(&report["error"]["details"]))
        .flatten()
        .filter(|kind| kind.can_resume());
    let unconfirmed_effects =
        (capacity_checkpoint || recovery_kind.is_some()) && has_unconfirmed_effects(&report);

    // Preserve outcome_unknown in the session-facing report while turning a
    // controlled stop into an explicit partial-effects marker.
    if !cancelled && let Some(items) = report.get_mut("observations").and_then(Value::as_array_mut)
    {
        for item in items {
            if item["call"]["name"] != "shell.run" {
                continue;
            }
            let Some(content) = item.pointer_mut("/output/content") else {
                continue;
            };
            if content["error"] == "cancelled"
                && content["outcome_unknown"] == true
                && (pause_requested || content["interrupted_by_update"] == true)
                && let Some(fields) = content.as_object_mut()
            {
                fields.remove("outcome_unknown");
                fields.insert("partial_effects_possible".into(), json!(true));
            }
        }
    }

    if pause_requested
        && !cancelled
        && !outcome_unknown(&report)
        && !unconfirmed_effects
        && ((!shutdown_drain && state == "completed" && !soft_pause)
            || report["error"]["code"] == "cancelled"
            || capacity_checkpoint
            || recovery_kind.is_some())
    {
        if let Some(fields) = report.as_object_mut() {
            fields.remove("error");
            fields.remove("wait");
            fields.remove("question");
        }
        let mut wake_at = tx.query_row(
            "SELECT (SELECT wake_at FROM run_waits WHERE run_id=?1)",
            [run],
            |row| row.get(0),
        )?;
        if shutdown_drain {
            report["daemon_drain"] = json!(true);
            report["wait"] = json!({"reason":"daemon_drain"});
            wake_at = None;
        } else if pause_reason.as_deref() == Some("stalled") {
            report["operator_paused"] = json!(true);
            report["stalled"] = json!(true);
            report["wait"] = json!({"reason":"stalled"});
        } else if pause_reason.as_deref() == Some("budget_soft") {
            report["operator_paused"] = json!(true);
            report["budget_soft"] = json!(true);
            report["wait"] = json!({"reason":"budget_soft"});
        } else {
            report["operator_paused"] = json!(true);
        }
        set_waiting_tx(tx, run, &report, wake_at)?;
        crate::repositories::events::append_tx(
            tx,
            "run.paused",
            run,
            &json!({
                "instance_id":agent,
                "reason":pause_reason.as_deref().unwrap_or("operator")
            }),
            at,
        )?;
        return Ok(());
    }

    if state == "completed" && !report["question"].is_null() && !outcome_unknown(&report) {
        if !report["question"].is_object() {
            return Err(crate::fault(400, "invalid_run_question"));
        }
        if !cancelled {
            let count = resume_count_tx(tx, run)?;
            let id = format!("{run}:{count}");
            report["question"]["id"] = json!(id);
            report["question"]["expires_at"] = json!(at + QUESTION_TIMEOUT_MS);
            set_waiting_tx(tx, run, &report, None)?;
            crate::repositories::events::append_tx(
                tx,
                "run.question",
                run,
                &report["question"],
                at,
            )?;
            return Ok(());
        }
        state = "cancelled";
        report["error"] = json!({"code":"cancelled"});
    }

    if outcome_unknown(&report) || unconfirmed_effects {
        state = "interrupted";
        if let Some(fields) = report.as_object_mut() {
            fields.remove("wait");
            fields.remove("question");
        }
    } else if state == "failed" && checkpoint {
        if cancelled {
            state = "cancelled";
            report["error"] = json!({"code":"cancelled"});
        } else if capacity_checkpoint && !pause_requested {
            let wait: CapacityWait = serde_json::from_value(report["error"]["details"].clone())?;
            report["wait"] = json!({
                "wake_at_ms":wait.wake_at_ms,"reason":"model_capacity",
                "group":wait.group,"capacity_reason":wait.reason,"queued_at_ms":wait.queued_at_ms,
            });
            set_waiting_tx(tx, run, &report, Some(wait.wake_at_ms))?;
            let mut event = report["wait"].clone();
            event["instance_id"] = json!(agent);
            crate::repositories::events::append_tx(tx, "run.waiting", run, &event, at)?;
            return Ok(());
        } else if let Some(kind) = recovery_kind {
            let attempts = report["model_recovery_attempts"]
                .as_u64()
                .unwrap_or_default();
            let max_retries = MODEL_RECOVERY_DELAYS_SECONDS.len();
            if let Some(wake_at) =
                model_recovery_deadline(&report["error"]["details"], attempts, at)
            {
                let attempt = attempts + 1;
                report["model_recovery_attempts"] = json!(attempt);
                let mut wait = json!({
                    "wake_at_ms":wake_at,"reason":"model_recovery","model_failure":kind,
                    "attempt":attempt,"max_retries":max_retries,
                });
                if let Some(group) = report["error"]["details"]["capacity_group"].as_str() {
                    wait["group"] = json!(group);
                }
                report["wait"] = wait.clone();
                set_waiting_tx(tx, run, &report, Some(wake_at))?;
                wait["instance_id"] = json!(agent);
                wait["error"] = report["error"].clone();
                crate::repositories::events::append_tx(tx, "run.waiting", run, &wait, at)?;
                return Ok(());
            }
            report["model_recovery_exhausted"] =
                json!({"attempts":attempts,"max_retries":max_retries});
        }
    } else if state == "completed" && !report["wait"].is_null() {
        let wake_at_ms = report["wait"]["wake_at_ms"]
            .as_i64()
            .ok_or_else(|| crate::fault(400, "invalid_run_wait"))?;
        let reason = report["wait"]["reason"].as_str().unwrap_or_default();
        if !cancelled {
            set_waiting_tx(tx, run, &report, Some(wake_at_ms))?;
            crate::repositories::events::append_tx(
                tx,
                "run.waiting",
                run,
                &json!({"instance_id":agent,"wake_at_ms":wake_at_ms,"reason":reason}),
                at,
            )?;
            return Ok(());
        }
        state = "cancelled";
        report
            .as_object_mut()
            .expect("wait is an object field")
            .remove("wait");
        report["error"] = json!({"code":"cancelled"});
    }

    if let Some(fields) = report.as_object_mut() {
        fields.remove("wait");
        fields.remove("question");
    }
    crate::repositories::runs::settle_run_tx(tx, run, agent, state, &report, at)
}

fn model_recovery_deadline(details: &Value, attempts: u64, at: i64) -> Option<i64> {
    let delay = *MODEL_RECOVERY_DELAYS_SECONDS.get(usize::try_from(attempts).ok()?)?;
    let retry_after = details["retry_after_seconds"]
        .as_u64()
        .unwrap_or_default()
        .min(300);
    let delay_ms = i64::try_from(delay.max(retry_after).saturating_mul(1_000)).unwrap_or(i64::MAX);
    Some(
        at.saturating_add(delay_ms).max(
            details["capacity_cooldown_until_ms"]
                .as_i64()
                .unwrap_or_default(),
        ),
    )
}

fn has_unconfirmed_effects(report: &Value) -> bool {
    report["observations"].as_array().is_some_and(|items| {
        items.iter().any(|item| {
            item["receipt"]["execution"] == "unknown"
                || (item["receipt"]["effect"] == "unknown" && !legacy_core_rejection(item))
        })
    })
}

// Older Core tools emitted dispatched/unknown for these preflight failures.
// Require matching output and receipt evidence for the exact tool and error.
// Other unknown effects remain unresolved even across delivery checkpoints.
fn legacy_core_rejection(item: &Value) -> bool {
    let receipt = &item["receipt"];
    let output = &item["output"];
    let code = receipt["error"]["code"].as_str();
    receipt["execution"] == "dispatched"
        && receipt["outcome"] == "error"
        && receipt["command_started"].is_null()
        && output["changed"] == false
        && output["content"]["error"].as_str() == code
        && matches!(
            (item["call"]["name"].as_str(), code),
            (Some("core.swarm.manage"), Some("invalid_arguments"))
                | (Some("core.note.save"), Some("invalid_board_note"))
                | (Some("core.audit.submit"), Some("audit_run_not_authorized"))
        )
}

fn merge_resumed_report(previous: Option<&str>, mut current: Value) -> PResult<Value> {
    let previous: Value = previous
        .map(serde_json::from_str)
        .transpose()?
        .unwrap_or(Value::Null);
    if let Some(attempts) = previous["model_recovery_attempts"].as_u64() {
        current["model_recovery_attempts"] = json!(attempts);
    }
    if current["metadata"]["interrupted_model_draft"].is_null()
        && let Some(draft) = previous["metadata"]["interrupted_model_draft"].as_str()
    {
        current["metadata"]["interrupted_model_draft"] = json!(draft);
    }
    if let Some(mut observations) = previous["observations"].as_array().cloned() {
        if let Some(current_observations) = current["observations"].as_array() {
            observations.extend(current_observations.iter().cloned());
        }
        current["observations"] = json!(observations);
    }
    for field in ["generation_ms", "execution_ms"] {
        if let Some(elapsed) = previous[field].as_u64() {
            current[field] = json!(elapsed.saturating_add(current[field].as_u64().unwrap_or(0)));
        }
    }
    if let Some(old) = previous["usage"].as_object() {
        if let Some(usage) = current["usage"].as_object_mut() {
            for field in ["input", "output", "cached_input"] {
                let sum = old
                    .get(field)
                    .and_then(Value::as_u64)
                    .zip(usage.get(field).and_then(Value::as_u64))
                    .map(|(earlier, later)| earlier.saturating_add(later));
                if let Some(sum) = sum {
                    usage.insert(field.into(), json!(sum));
                } else {
                    usage.remove(field);
                }
            }
        } else {
            current["usage"] = previous["usage"].clone();
        }
    }
    Ok(current)
}

pub(crate) fn outcome_unknown(report: &Value) -> bool {
    fn marker(key: &str, value: &Value) -> bool {
        match key {
            "code" | "error" => value.as_str().is_some_and(|s| s.contains("outcome_unknown")),
            "outcome_unknown" => value == &Value::Bool(true),
            _ => false,
        }
    }

    fn scan(value: &Value) -> bool {
        match value {
            Value::Object(map) => map.iter().any(|(key, child)| {
                marker(key, child) || (!matches!(key.as_str(), "arguments" | "call") && scan(child))
            }),
            Value::Array(items) => items.iter().any(scan),
            _ => false,
        }
    }

    fn uncertain_observation(item: &Value) -> bool {
        // A successful read may describe failures of *other* tasks. Only
        // trust the host receipt at the report boundary, never nested data.
        let receipt = &item["receipt"];
        if receipt["outcome"] == "returned"
            && matches!(receipt["execution"].as_str(), Some("dispatched" | "reused"))
            && receipt["effect"] == "none"
            && item["output"]["changed"] == false
        {
            let content = &item["output"]["content"];
            return scan(receipt)
                || marker("outcome_unknown", &content["outcome_unknown"])
                || marker("code", &content["code"])
                || marker("error", &content["error"])
                || scan(&content["error"]);
        }
        scan(item)
    }

    let Some(fields) = report.as_object() else { return scan(report) };
    fields.iter().any(|(key, value)| {
        if key == "observations" && let Some(items) = value.as_array() {
            return items.iter().any(uncertain_observation);
        }
        marker(key, value) || (!matches!(key.as_str(), "arguments" | "call") && scan(value))
    })
}
