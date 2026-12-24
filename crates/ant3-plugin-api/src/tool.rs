//! Shared typed tool execution contract.
use crate::CancellationToken;
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::sync::atomic::{AtomicU64, Ordering};

#[derive(Debug, Clone, Serialize, Deserialize, thiserror::Error, PartialEq, Eq)]
#[error("{code}")]
pub struct Error {
    pub code: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub details: Value,
}
impl Error {
    pub fn new(code: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: None,
            details: Value::Null,
        }
    }
}
impl Error {
    pub fn explain(mut self, message: impl Into<String>, details: Value) -> Self {
        self.message = Some(message.into());
        self.details = details;
        self
    }
}
pub type Result<T> = std::result::Result<T, Error>;
#[derive(Clone, Serialize)]
pub struct Context {
    pub run_id: String,
    pub source: String,
    pub event_id: String,
    /// Identity of the admitted tool call within this delivery.
    pub call_id: String,
    pub task: String,
    pub original_text: String,
    pub metadata: Value,
}
impl Context {
    /// Deterministic key for replay of this admitted operation. Business keys
    /// (note identity, schedule identity, versions) remain separate.
    pub fn operation_key(&self, tool: &str) -> String {
        let identity = serde_json::json!([self.source, self.event_id, self.call_id, tool]);
        crate::workspace::digest(identity.to_string())
    }
}
#[derive(Clone, Serialize, Deserialize)]
pub struct ToolSpec {
    pub name: String,
    pub description: String,
    pub parameters: Value,
    pub mutates: bool,
}
#[derive(Clone, Serialize, Deserialize)]
pub struct Call {
    pub id: String,
    pub name: String,
    pub arguments: Value,
}
#[derive(Clone, Serialize, Deserialize)]
pub struct ToolOutput {
    pub content: Value,
    pub changed: bool,
}
#[derive(Clone, Serialize, Deserialize)]
pub struct Observation {
    pub call: Call,
    pub output: ToolOutput,
}
/// Counts output observed during a tool call without exposing its contents.
#[derive(Default)]
pub struct ToolProgress(AtomicU64);

impl ToolProgress {
    pub fn record_output(&self, bytes: usize) {
        self.0.fetch_add(bytes as u64, Ordering::Relaxed);
    }

    pub fn output_bytes(&self) -> u64 {
        self.0.load(Ordering::Relaxed)
    }
}

#[async_trait]
pub trait Tool: Send + Sync {
    fn spec(&self) -> ToolSpec;
    /// Optional final text for an accepted required action. Only consulted
    /// after a single changed receipt and its checkpoint have succeeded.
    fn completion(&self, _receipt: &Observation) -> Option<String> {
        None
    }
    /// Opt in only when independent calls can overlap safely, including calls
    /// to this same tool. Shared caches, budgets and other internal state must
    /// synchronize themselves. Mutating tools remain execution barriers.
    fn parallel_safe(&self) -> bool {
        false
    }
    /// Validate untrusted arguments before any effect. Mutating tools must be
    /// idempotent by context.source/event_id and return a committed receipt.
    /// Once execution begins the harness never drops this future on cancellation.
    async fn execute(
        &self,
        context: &Context,
        arguments: Value,
        cancel: CancellationToken,
    ) -> Result<ToolOutput>;

    /// Override to report output as it arrives. Existing tools still receive heartbeats.
    async fn execute_with_progress(
        &self,
        context: &Context,
        arguments: Value,
        cancel: CancellationToken,
        _progress: &ToolProgress,
    ) -> Result<ToolOutput> {
        self.execute(context, arguments, cancel).await
    }
}

/// Device workspace service injected by the host into local tool providers.
pub trait WorkspaceAccess: Send + Sync {
    fn workdir(&self, arguments: &Value) -> Result<Option<std::path::PathBuf>>;
    fn resolve(&self, root: &std::path::Path, path: &str) -> Result<std::path::PathBuf>;
}

pub struct PublicPage {
    pub pdf: Option<std::sync::Arc<[u8]>>,
    pub resolved_url: Option<String>,
    pub markdown: std::sync::Arc<std::sync::OnceLock<String>>,
    pub url: String,
    pub media: String,
    pub text: String,
    pub digest: String,
    pub incomplete: bool,
}

/// Opaque reference to an observed snapshot, scoped to its execution Run.
/// It identifies evidence; a caller must still check the recorded receipt.
pub fn source_reference(run: &str, url: &str, digest: &str) -> String {
    let identity = serde_json::json!([run, url, digest]);
    let digest = crate::workspace::digest(identity.to_string());
    let hex = digest
        .strip_prefix("sha256:")
        .expect("workspace digest uses SHA-256");
    format!("src_{}", &hex[..32])
}

pub fn valid_source_reference(reference: &str) -> bool {
    reference.strip_prefix("src_").is_some_and(|suffix| {
        suffix.len() == 32 && suffix.bytes().all(|byte| byte.is_ascii_hexdigit())
    })
}

pub fn source_references_schema() -> Value {
    serde_json::json!({"type":"array","maxItems":8,"uniqueItems":true,
        "description":"Optional source_ref values from readable web.read or public browser receipts in this Run.",
        "items":{"type":"string","pattern":"^src_[a-f0-9]{32}$"}})
}
