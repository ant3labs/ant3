//! Persisted deadlines and graceful retirement, independent of live cancellation tokens.
use ant3_storage::error::{PResult, fault};
use ant3_storage::now;
use crate::store::Store;
use rusqlite::Transaction;
use serde_json::Value;

pub(crate) fn drain(tx: &Transaction<'_>, agent: &str, expired: bool) -> PResult<Value> {
    ant3_storage::repositories::lifecycle::drain_tx(tx, agent, expired, now())
}

pub(crate) fn reconcile(tx: &Transaction<'_>) -> PResult<()> {
    ant3_storage::repositories::lifecycle::reconcile_tx(tx, now())
}

impl Store {
    pub fn reconcile_lifecycle(&self) -> PResult<()> {
        let unknown_cost = self.settings_config()?.energy.unknown_cost;
        self.database()
            .reconcile_lifecycle(now(), unknown_cost)
    }
}

impl Store {
    pub fn transition(&self, agent: &str, action: &str) -> PResult<Value> {
        if action != "drain" {
            self.reconcile_lifecycle()?;
            let state = self
                .database()
                .instance_state(agent)?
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
            return self
                .database()
                .transition_instance(agent, next, None, now());
        }
        self.reconcile_lifecycle()?;
        self.database().drain_instance(agent, "drain", now())
    }
    pub fn instance_exists(&self, agent: &str) -> PResult<bool> {
        self.database().instance_exists(agent)
    }
    pub fn active_sessions(&self) -> PResult<Vec<String>> {
        self.database().active_sessions()
    }
}
