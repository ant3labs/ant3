//! Narrow contracts shared by the daemon host and execution runtime.

use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RunLease {
    pub run_id: String,
    pub worker_id: String,
    pub generation: i64,
    pub token: String,
}

impl RunLease {
    pub fn belongs_to(&self, worker_id: &str) -> bool {
        self.worker_id == worker_id
    }
}

#[derive(Debug)]
pub struct ClaimedRun {
    pub lease: RunLease,
    pub payload: Value,
}
