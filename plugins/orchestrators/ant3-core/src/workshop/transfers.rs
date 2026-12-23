//! Immutable artifact transfer policy; the host supplies network and storage operations.
use ant3_plugin_api::error::{PResult, fault};
use serde_json::Value;
use sha2::{Digest, Sha256};

pub const CHUNK: usize = 1024 * 1024;

pub fn validate_offset(offset: usize) -> PResult<()> {
    if !offset.is_multiple_of(CHUNK)
        || offset >= ant3_plugin_api::workspace::WORKSPACE_ARTIFACT_BYTES
    {
        return Err(fault(400, "invalid_artifact_offset"));
    }
    Ok(())
}

pub fn checksum(data: &[u8]) -> String {
    format!("sha256:{}", hex_digest(&Sha256::digest(data)))
}

fn hex_digest(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

pub fn metadata(meta: &Value) -> PResult<(&str, usize)> {
    let digest = meta["digest"]
        .as_str()
        .ok_or_else(|| fault(409, "missing_digest"))?;
    let size = meta["bytes"]
        .as_u64()
        .filter(|size| *size <= ant3_plugin_api::workspace::WORKSPACE_ARTIFACT_BYTES as u64)
        .ok_or_else(|| fault(413, "file_too_large"))? as usize;
    Ok((digest, size))
}

pub struct Chunk {
    pub bytes: Vec<u8>,
    pub digest: String,
}

#[async_trait::async_trait]
pub trait TransferHost: Send + Sync {
    fn cached(&self, digest: &str, offset: usize) -> PResult<Option<Vec<u8>>>;
    async fn fetch(&self, digest: &str, offset: usize, size: usize) -> PResult<Chunk>;
    fn save(&self, digest: &str, offset: usize, chunk: &Chunk) -> PResult<()>;
    fn discard(&self, digest: &str) -> PResult<()>;
    fn complete(&self, digest: &str, size: usize) -> PResult<()>;
}

pub async fn preserve(host: &dyn TransferHost, meta: &Value) -> PResult<usize> {
    let (digest, size) = metadata(meta)?;
    let mut hash = Sha256::new();
    let mut reused = 0;
    for offset in (0..size).step_by(CHUNK) {
        let expected_size = (size - offset).min(CHUNK);
        let data = if let Some(bytes) = host.cached(digest, offset)? {
            if bytes.len() != expected_size {
                host.discard(digest)?;
                return Err(fault(409, "invalid_chunk_size"));
            }
            reused += bytes.len();
            bytes
        } else {
            let chunk = host.fetch(digest, offset, expected_size).await?;
            if chunk.bytes.len() != expected_size {
                return Err(fault(409, "invalid_chunk_size"));
            }
            if checksum(&chunk.bytes) != chunk.digest {
                return Err(fault(409, "invalid_chunk_digest"));
            }
            host.save(digest, offset, &chunk)?;
            chunk.bytes
        };
        hash.update(&data);
    }
    if format!("sha256:{}", hex_digest(&hash.finalize())) != digest {
        host.discard(digest)?;
        return Err(fault(409, "workspace_artifact_integrity"));
    }
    host.complete(digest, size)?;
    Ok(reused)
}

/// Verify the whole cached artifact before publishing a stream, then fence
/// individual chunks by digest at consumption time.
pub fn offline_plan(
    meta: &Value,
    mut cached: impl FnMut(&str, usize) -> Option<Vec<u8>>,
) -> Option<Vec<(usize, [u8; 32])>> {
    let (digest, size) = metadata(meta).ok()?;
    let mut hash = Sha256::new();
    let mut parts = Vec::new();
    for offset in (0..size).step_by(CHUNK) {
        let data = cached(digest, offset)?;
        if data.len() != CHUNK.min(size - offset) {
            return None;
        }
        hash.update(&data);
        parts.push((offset, Sha256::digest(&data).into()));
    }
    (format!("sha256:{}", hex_digest(&hash.finalize())) == digest).then_some(parts)
}

pub fn verified_chunk(data: &[u8], expected: [u8; 32]) -> bool {
    let actual: [u8; 32] = Sha256::digest(data).into();
    actual == expected
}
