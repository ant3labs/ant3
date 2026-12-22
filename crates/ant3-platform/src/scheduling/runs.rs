//! Run queue, settlement and startup recovery.
use crate::store::Store;
use ant3_storage::error::{PResult, fault};
use ant3_storage::now;
use rusqlite::Transaction;
use serde_json::{Value, json};

impl Store {
    pub fn run_delivery_id(run: &str, resume_count: u32) -> String {
        if resume_count == 0 {
            run.to_owned()
        } else {
            format!("{run}:resume:{resume_count}")
        }
    }
    pub fn cancel(&self, run: &str) -> PResult<Value> {
        let unknown_cost = self.settings_config()?.energy.unknown_cost;
        self.database().cancel_run(run, now(), unknown_cost)
    }
    pub fn cancel_requested(&self, run: &str) -> PResult<bool> {
        self.database().cancel_requested(run)
    }
    pub fn recover_startup(&self) -> PResult<()> {
        ant3_storage::repositories::runs::recover_startup(
            self.database(),
            now(),
            QUESTION_TIMEOUT_MS,
        )
    }
    pub fn run(&self, id: &str) -> PResult<Value> {
        let body = self
            .database()
            .run_json(id)?
            .ok_or_else(|| fault(404, "run_not_found"))?;
        Ok(serde_json::from_str(&body)?)
    }
}
pub(super) const QUESTION_TIMEOUT_MS: i64 = 15 * 60 * 1000;

pub(crate) fn cancel_parked_run(tx: &Transaction<'_>, run: &str, agent: &str) -> PResult<()> {
    let previous = ant3_storage::repositories::runs::report_tx(tx, run)?;
    let mut report: Value = previous
        .as_deref()
        .map(serde_json::from_str)
        .transpose()?
        .unwrap_or_else(|| json!({}));
    if let Some(fields) = report.as_object_mut() {
        fields.remove("wait");
        fields.remove("question");
    }
    report["error"] = json!({"code":"cancelled"});
    ant3_storage::repositories::runs::set_run_cancelled_tx(tx, run)?;
    settle_run(tx, run, agent, "cancelled", &report)
}

fn settle_run(
    tx: &Transaction<'_>,
    run: &str,
    agent: &str,
    state: &str,
    report: &Value,
) -> PResult<()> {
    ant3_storage::repositories::runs::settle_run_tx(tx, run, agent, state, report, now())
}
