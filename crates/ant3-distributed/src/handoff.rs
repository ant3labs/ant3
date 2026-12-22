use crate::protocol::{DeviceId, RunId, TaskId, WorkshopId};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum HandoffState {
    Requested,
    Accepted,
    Rejected,
    Completed,
    UnknownOutcome,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct HandoffRequest {
    pub workshop: WorkshopId,
    pub task: TaskId,
    pub run: RunId,
    pub from: DeviceId,
    pub to: DeviceId,
    pub reason: String,
    pub state: HandoffState,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct HandoffReceipt {
    pub run: RunId,
    pub from: DeviceId,
    pub to: DeviceId,
    pub state: HandoffState,
    pub observed_at: i64,
    pub result_digest: Option<String>,
}
