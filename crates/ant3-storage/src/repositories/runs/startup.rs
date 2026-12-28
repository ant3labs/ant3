//! Atomic daemon-start recovery for running and leased Runs.

use super::{
    clear_expired_leases_tx, ensure_wait_tx, expire_questions_tx, pause_reason_tx,
    running_runs_tx, set_waiting_tx,
};
use crate::PResult;
use serde_json::{Value, json};

pub fn recover_startup(db: &crate::Database, at: i64, question_timeout_ms: i64) -> PResult<()> {
    db.immediate_transaction(|tx| {
        expire_questions_tx(tx, at + question_timeout_ms)?;
        // The daemon holds the exclusive process lock before entering this command.
        crate::repositories::leases::recover_unstarted_leases_tx(tx, at)?;
        crate::repositories::presets::refresh_wandering_runtime_tx(tx)?;
        clear_expired_leases_tx(tx)?;
        for (run, agent, resume_count) in running_runs_tx(tx)? {
            recover_running_run(tx, &run, &agent, resume_count, at)?;
        }
        wake_shutdown_drained_runs_tx(tx, at)?;
        Ok(())
    })
}

fn waiting_report(mut report: Value, operator_paused: bool, wait_reason: Option<&str>) -> Value {
    if let Some(fields) = report.as_object_mut() {
        for key in [
            "error",
            "wait",
            "question",
            "operator_paused",
            "daemon_drain",
        ] {
            fields.remove(key);
        }
        if operator_paused {
            fields.insert("operator_paused".into(), json!(true));
        }
        if let Some(reason) = wait_reason {
            fields.insert("wait".into(), json!({"reason": reason}));
        }
    }
    report
}

fn wake_shutdown_drained_runs_tx(tx: &rusqlite::Transaction<'_>, at: i64) -> PResult<()> {
    let runs = {
        let mut statement = tx.prepare(
            "SELECT r.id FROM runs r JOIN run_pauses p ON p.run_id=r.id
             WHERE p.reason='shutdown' AND r.state='waiting' AND r.cancel_requested=0",
        )?;
        statement
            .query_map([], |row| row.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()?
    };
    for run in runs {
        ensure_wait_tx(tx, &run, Some(at))?;
        recovered_event_detail(tx, &run, "waiting", "daemon_drain", at)?;
    }
    let cancelled = {
        let mut statement = tx.prepare(
            "SELECT r.id,r.instance_id FROM runs r JOIN run_pauses p ON p.run_id=r.id
             WHERE p.reason='shutdown' AND r.state='waiting' AND r.cancel_requested=1",
        )?;
        statement
            .query_map([], |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)))?
            .collect::<Result<Vec<_>, _>>()?
    };
    for (run, agent) in cancelled {
        super::finish_run_tx(
            tx,
            &run,
            &agent,
            "cancelled",
            json!({"error":{"code":"cancelled"}}),
            at,
        )?;
    }
    Ok(())
}

fn recover_running_run(
    tx: &rusqlite::Transaction<'_>,
    run: &str,
    agent: &str,
    resume_count: u32,
    at: i64,
) -> PResult<()> {
    let pause_reason = pause_reason_tx(tx, run)?;
    let session = crate::Database::load_session_json_tx(tx, agent)?;
    let delivery = serde_json::to_string(&("platform", delivery_id(run, resume_count)))?;
    let known = session
        .as_ref()
        .and_then(|s| s["completed"].get(&delivery))
        .cloned();
    if let Some(report) = known.as_ref()
        && report["error"]["code"] == "interrupted_before_dispatch"
    {
        if !super::cancel_allowed_tx(tx, run)? {
            super::finish_run_tx(
                tx,
                run,
                agent,
                "cancelled",
                json!({"error":{"code":"cancelled"}}),
                at,
            )?;
            let state = super::run_state_tx(tx, run)?;
            recovered_event(tx, run, &state, at)?;
            return Ok(());
        }
        if matches!(
            pause_reason.as_deref(),
            Some("operator" | "stalled" | "budget_soft")
        ) {
            let reason = match pause_reason.as_deref() {
                Some("stalled" | "budget_soft") => pause_reason.as_deref(),
                _ => None,
            };
            let report = waiting_report(report.clone(), true, reason);
            set_waiting_tx(tx, run, &report, None)?;
            recovered_event_detail(
                tx,
                run,
                "waiting",
                if pause_reason.as_deref() == Some("operator") {
                    "operator_paused"
                } else {
                    pause_reason.as_deref().unwrap_or("operator_paused")
                },
                at,
            )?;
            return Ok(());
        }
        let wait_reason = if pause_reason.as_deref() == Some("shutdown") {
            "daemon_drain"
        } else {
            "crash_recovery"
        };
        let report = waiting_report(report.clone(), false, Some(wait_reason));
        set_waiting_tx(tx, run, &report, Some(at))?;
        recovered_event_detail(tx, run, "waiting", wait_reason, at)?;
        return Ok(());
    }
    let (state, report) = if let Some(report) = known {
        let state = match report["error"]["code"].as_str() {
            None => "completed",
            Some("interrupted_outcome_unknown") => "interrupted",
            Some("cancelled") => "cancelled",
            Some(_) => "failed",
        };
        (state, report)
    } else if resume_count > 0
        && session
            .as_ref()
            .is_some_and(|s| s["inputs"].get(&delivery).is_none())
    {
        let cancelled = !super::cancel_allowed_tx(tx, run)?;
        if cancelled {
            ("cancelled", json!({"error":{"code":"cancelled"}}))
        } else {
            super::queue_run_tx(tx, run)?;
            recovered_event(tx, run, "queued", at)?;
            return Ok(());
        }
    } else {
        (
            "interrupted",
            json!({"error":{"code":"interrupted_outcome_unknown"}}),
        )
    };
    super::finish_run_tx(tx, run, agent, state, report, at)?;
    let state = super::run_state_tx(tx, run)?;
    recovered_event(tx, run, &state, at)
}

fn recovered_event(tx: &rusqlite::Transaction<'_>, run: &str, state: &str, at: i64) -> PResult<()> {
    crate::repositories::events::append_tx(tx, "run.recovered", run, &json!({"state":state}), at)
}

fn recovered_event_detail(
    tx: &rusqlite::Transaction<'_>,
    run: &str,
    state: &str,
    reason: &str,
    at: i64,
) -> PResult<()> {
    crate::repositories::events::append_tx(
        tx,
        "run.recovered",
        run,
        &json!({"state":state,"reason":reason}),
        at,
    )
}

fn delivery_id(run: &str, resume_count: u32) -> String {
    if resume_count == 0 {
        run.to_owned()
    } else {
        format!("{run}:resume:{resume_count}")
    }
}
