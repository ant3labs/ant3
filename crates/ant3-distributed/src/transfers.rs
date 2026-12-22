use crate::protocol::{ArtifactId, DeviceId, WorkshopId};
use serde::{Deserialize, Serialize};

pub const MAX_CHUNK_BYTES: u64 = 4 * 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ChunkRange {
    pub offset: u64,
    pub size: u64,
    pub digest: String,
}

impl ChunkRange {
    pub fn end(&self) -> Option<u64> {
        self.offset.checked_add(self.size)
    }

    pub fn validate(&self) -> Result<(), &'static str> {
        if self.size == 0 || self.size > MAX_CHUNK_BYTES {
            return Err("invalid_chunk_size");
        }
        if self.digest.trim().is_empty() {
            return Err("chunk_digest_required");
        }
        self.end().ok_or("chunk_offset_overflow").map(|_| ())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TransferPlan {
    pub workshop: WorkshopId,
    pub artifact: ArtifactId,
    pub source: DeviceId,
    pub destination: DeviceId,
    pub total_bytes: u64,
    pub chunks: Vec<ChunkRange>,
}

impl TransferPlan {
    pub fn validate(&self) -> Result<(), &'static str> {
        if self.source == self.destination {
            return Err("transfer_endpoints_equal");
        }
        let mut end = 0;
        for chunk in &self.chunks {
            chunk.validate()?;
            if chunk.offset != end {
                return Err("non_contiguous_chunks");
            }
            end = chunk.end().ok_or("chunk_offset_overflow")?;
        }
        if end != self.total_bytes {
            return Err("transfer_size_mismatch");
        }
        Ok(())
    }
}
