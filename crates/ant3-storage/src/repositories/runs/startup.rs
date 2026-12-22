//! Atomic daemon-start recovery for running and leased Runs.

use super::{clear_expired_leases_tx, expire_questions_tx, running_runs_tx, session_body_tx};
use crate::PResult;
use ant3::session::Session;
use serde_json::json;

pub fn recover_startup(db: &crate::Database, at: i64, question_timeout_ms: i64) -> PResult<()> {
    db.immediate_transaction(|tx| {
        expire_questions_tx(tx, at + question_timeout_ms)?;
        // The daemon holds the exclusive process lock before entering this command.
        crate::repositories::leases::recover_unstarted_leases_tx(tx, at)?;
        crate::repositories::presets::refresh_wandering_models_tx(tx)?;
        clear_expired_leases_tx(tx)?;
        for (run, agent, resume_count) in running_runs_tx(tx)? {
            recover_running_run(tx, &run, &agent, resume_count, at)?;
        }
        Ok(())
    })
}

fn recover_running_run(
    tx: &rusqlite::Transaction<'_>,
    run: &str,
    agent: &str,
    resume_count: u32,
    at: i64,
) -> PResult<()> {
    let existing = session_body_tx(tx, agent)?;
    let session = existing
        .map(|body| serde_json::from_str::<Session>(&body))
        .transpose()?;
    let delivery = serde_json::to_string(&("platform", delivery_id(run, resume_count)))?;
    let known = session.as_ref().and_then(|s| s.completed.get(&delivery));
    if resume_count > 0
        && known.is_some_and(|report| {
            report
                .error
                .as_ref()
                .is_some_and(|e| e.code == "interrupted_before_dispatch")
        })
        && super::cancel_allowed_tx(tx, run)?
    {
        super::bump_resume_tx(tx, run)?;
        super::queue_run_tx(tx, run)?;
        super::reopen_input_cursor_tx(tx, run)?;
        recovered_event(tx, run, "queued", at)?;
        return Ok(());
    }
    let (state, report) = if let Some(report) = known {
        let state = match report.error.as_ref().map(|e| e.code.as_str()) {
            None => "completed",
            Some("interrupted_outcome_unknown") => "interrupted",
            Some("cancelled") => "cancelled",
            Some(_) => "failed",
        };
        (state, serde_json::to_value(report)?)
    } else if resume_count > 0
        && session
            .as_ref()
            .is_some_and(|s| !s.inputs.contains_key(&delivery))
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

fn delivery_id(run: &str, resume_count: u32) -> String {
    if resume_count == 0 {
        run.to_owned()
    } else {
        format!("{run}:resume:{resume_count}")
    }
}

