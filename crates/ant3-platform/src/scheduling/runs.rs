//! Run queue, settlement and startup recovery.
use crate::store::Store;
use ant3_storage::error::{PResult, fault};
use ant3_storage::now;
use serde_json::Value;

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
    pub fn cancel_workshop_run(&self, run: &str) -> PResult<Value> {
        let unknown_cost = self.settings_config()?.energy.unknown_cost;
        self.database().cancel_workshop_run(run, now(), unknown_cost)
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
        let mut value: Value = serde_json::from_str(&body)?;
        if let Some(config) = self.run_config_snapshot_for(id)? {
            value["config"] = config;
        }
        Ok(value)
    }
}
pub(super) const QUESTION_TIMEOUT_MS: i64 = 15 * 60 * 1000;
