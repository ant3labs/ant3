use crate::{
    protocol::{ArtifactId, DeviceId, WorkshopId},
    transfers::ChunkRange,
};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ArtifactManifest {
    pub workshop: WorkshopId,
    pub artifact: ArtifactId,
    pub source_run: String,
    pub total_bytes: u64,
    pub digest: String,
    pub chunks: Vec<ChunkRange>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum DeliveryStatus {
    Planned,
    Transferring,
    Preserved,
    Committed,
    Rejected,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ArtifactDelivery {
    pub manifest: ArtifactManifest,
    pub destination: DeviceId,
    pub status: DeliveryStatus,
    pub received_chunks: Vec<u64>,
}

impl ArtifactDelivery {
    pub fn complete(&self) -> bool {
        self.status == DeliveryStatus::Committed
            && self.received_chunks.len() == self.manifest.chunks.len()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DeliveryConflict {
    pub artifact: ArtifactId,
    pub device: DeviceId,
    pub expected_digest: String,
    pub actual_digest: String,
}
