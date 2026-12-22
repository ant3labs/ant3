use crate::protocol::{DeviceId, Generation, WorkshopId};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MirrorVersion {
    pub workshop: WorkshopId,
    pub device: DeviceId,
    pub generation: Generation,
    pub sequence: u64,
    pub digest: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ReplicationCursor {
    pub device: DeviceId,
    pub sequence: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ReplicationRecord {
    pub sequence: u64,
    pub event: String,
    pub body: serde_json::Value,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ReplicationBatch {
    pub mirror: MirrorVersion,
    pub previous: ReplicationCursor,
    pub records: Vec<ReplicationRecord>,
}

impl ReplicationBatch {
    pub fn is_contiguous(&self) -> bool {
        self.records
            .iter()
            .enumerate()
            .all(|(index, record)| record.sequence == self.previous.sequence + index as u64 + 1)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ReplicationConflict {
    pub key: String,
    pub local_digest: String,
    pub remote_digest: String,
    pub generation: Generation,
}
