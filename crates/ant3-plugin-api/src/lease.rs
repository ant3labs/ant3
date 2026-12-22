//! Transport contracts for an execution lease.

use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, Serialize, Deserialize)]
pub struct RunLease {
    pub run_id: String,
    pub worker_id: String,
    pub generation: i64,
    pub token: String,
}

pub struct ClaimedRun {
    pub lease: RunLease,
    pub payload: Value,
}

impl RunLease {
    pub fn belongs_to(&self, worker_id: &str) -> bool {
        self.worker_id == worker_id
    }
}
