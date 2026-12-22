//! Shared workspace transfer limits used by host and execution plugins.
pub const WORKSPACE_TEXT_BYTES: usize = 8 * 1024 * 1024;
pub const WORKSPACE_ARTIFACT_BYTES: usize = 512 * 1024 * 1024;

use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WriteInput {
    pub path: String,
    pub content: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PublishInput {
    pub name: String,
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default)]
    pub value: Option<Value>,
}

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
