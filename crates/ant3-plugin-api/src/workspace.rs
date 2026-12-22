//! Shared workspace transfer limits used by host and execution plugins.
pub const WORKSPACE_TEXT_BYTES: usize = 8 * 1024 * 1024;
pub const WORKSPACE_ARTIFACT_BYTES: usize = 512 * 1024 * 1024;

/// Stable content identity shared by workspace hosts and execution plugins.
pub fn digest(content: impl AsRef<[u8]>) -> String {
    use sha2::{Digest, Sha256};
    format!(
        "sha256:{}",
        Sha256::digest(content.as_ref())
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>()
    )
}
