//! Persisted deadlines and graceful retirement, independent of live cancellation tokens.
use ant3_storage::error::{PResult, fault};
use ant3_storage::now;
use crate::{
    store::{Store, event},
};
use rusqlite::Transaction;
use serde_json::{Value, json};

pub(crate) fn drain(tx: &Transaction<'_>, agent: &str, expired: bool) -> PResult<Value> {
    let state = ant3_storage::repositories::lifecycle::instance_state_tx(tx, agent)?
        .ok_or_else(|| fault(404, "instance_not_found"))?;
    if state == "terminated" {
        return Ok(json!({"id":agent,"state":state}));
    }
    if expired {
        for (run, state) in ant3_storage::repositories::lifecycle::active_instance_runs_tx(tx, agent)? {
            event(
                tx,
                "run.cancel_requested",
                &run,
                json!({"reason":"ttl_expired","instance_id":agent}),
            )?;
            if state == "running" {
                ant3_storage::repositories::runs::set_run_cancelled_tx(tx, &run)?;
            } else {
                crate::scheduling::runs::cancel_parked_run(tx, &run, agent)?;
            }
        }
    }
    let active = ant3_storage::repositories::lifecycle::instance_has_active_runs_tx(tx, agent)?;
    let next = if active { "draining" } else { "terminated" };
    ant3_storage::repositories::lifecycle::set_instance_state_tx(tx, agent, next)?;
    if state != next {
        event(
            tx,
            "instance.transitioned",
            agent,
            json!({"from":state,"to":next,"reason":if expired {"ttl_expired"} else {"drain"}}),
        )?;
    }
    Ok(json!({"id":agent,"state":next}))
}

pub(crate) fn reconcile(tx: &Transaction<'_>) -> PResult<()> {
    let agents = ant3_storage::repositories::lifecycle::expiring_instances_tx(tx, now())?;
    for agent in agents {
        drain(tx, &agent, true)?;
    }
    let drained = ant3_storage::repositories::lifecycle::draining_instances_tx(tx)?;
    for agent in drained {
        drain(tx, &agent, false)?;
    }
    Ok(())
}

impl Store {
    pub fn reconcile_lifecycle(&self) -> PResult<()> {
        self.transaction(reconcile)
    }
}

impl Store {
    pub fn transition(&self, agent: &str, action: &str) -> PResult<Value> {
        self.transaction(|tx| {
            crate::lifecycle::reconcile(tx)?;
            if action == "drain" {
                return crate::lifecycle::drain(tx, agent, false);
            }
            let state = ant3_storage::repositories::lifecycle::instance_state_tx(tx, agent)?
                .ok_or_else(|| fault(404, "instance_not_found"))?;
            let next = match (state.as_str(), action) {
                ("ready" | "suspended", "terminate") => "terminated",
                ("ready", "suspend") => "suspended",
                ("suspended", "resume") => "ready",
                ("terminated", "terminate") => "terminated",
                ("suspended", "suspend") => "suspended",
                ("ready", "resume") => "ready",
                _ => return Err(fault(409, "invalid_transition_or_instance_busy")),
            };
            ant3_storage::repositories::lifecycle::set_instance_state_tx(tx, agent, next)?;
            event(
                tx,
                "instance.transitioned",
                agent,
                json!({"from":state,"to":next}),
            )?;
            Ok(json!({"id":agent,"state":next}))
        })
    }
    pub fn instance_exists(&self, agent: &str) -> PResult<bool> {
        self.transaction(|tx| ant3_storage::repositories::lifecycle::exists_tx(tx, agent))
    }
    pub fn active_sessions(&self) -> PResult<Vec<String>> {
        self.transaction(ant3_storage::repositories::lifecycle::active_sessions_tx)
    }
}
