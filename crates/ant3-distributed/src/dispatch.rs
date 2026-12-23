use crate::{
    leases::Lease,
    protocol::{DeviceId, RunId, TaskId, WorkshopId},
};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DispatchRequest {
    pub workshop: WorkshopId,
    pub task: TaskId,
    pub requested_by: DeviceId,
    pub required_capabilities: Vec<String>,
    pub preferred_device: Option<DeviceId>,
    pub idempotency_key: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Assignment {
    pub task: TaskId,
    pub run: RunId,
    pub device: DeviceId,
    pub lease: Lease,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum DispatchState {
    Proposed,
    Reserved,
    Running,
    Completed,
    Failed,
    Cancelled,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DispatchRecord {
    pub request: DispatchRequest,
    pub state: DispatchState,
    pub assignment: Option<Assignment>,
}
