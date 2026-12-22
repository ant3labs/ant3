use crate::protocol::{DeviceId, Generation, RunId};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
pub struct FencingToken {
    pub generation: u64,
    pub sequence: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Lease {
    pub run: RunId,
    pub owner: DeviceId,
    pub generation: Generation,
    pub fencing: FencingToken,
    pub expires_at: i64,
}

impl Lease {
    pub fn is_live(&self, now: i64) -> bool {
        self.expires_at > now
    }

    pub fn belongs_to(&self, device: &str) -> bool {
        self.owner == device
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub enum LeaseDecision {
    Granted(Lease),
    Renewed(Lease),
    RejectedStale,
    RejectedOwned,
    RejectedFenced,
}
