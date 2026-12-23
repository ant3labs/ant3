use crate::{
    leases::Lease,
    protocol::{DeviceId, RunId},
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RemoteWorkerSession {
    pub worker: DeviceId,
    pub host: DeviceId,
    pub run: RunId,
    pub lease: Lease,
    pub connected_at: i64,
    pub last_seen: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub enum WorkerOperation {
    Claim,
    Renew {
        lease: Lease,
    },
    ToolPermit {
        name: String,
        call_id: String,
        digest: String,
    },
    ToolReceipt {
        name: String,
        call_id: String,
        success: bool,
        content: Value,
    },
    Progress {
        content: Value,
    },
    Finish {
        outcome: String,
        report: Value,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WorkerReceipt {
    pub worker: DeviceId,
    pub run: RunId,
    pub operation: String,
    pub accepted: bool,
    pub fencing: String,
}
