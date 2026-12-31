//! Shared typed tool execution contract.
use crate::CancellationToken;
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering};
mod names;
pub use names::{model_tool_mentions, model_tool_name};
#[path = "tool_receipt.rs"]
mod receipt;
pub use receipt::{ToolEffect, ToolExecution, ToolOutcome, ToolReceipt, ToolRetry};

#[derive(Debug, Clone, Serialize, Deserialize, thiserror::Error, PartialEq, Eq)]
#[error("{code}")]
pub struct Error {
    pub code: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub details: Box<Value>,
    /// Explicit preflight rejection from the layer that checked the call.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rejected: Option<ToolRetry>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effect: Option<ToolEffect>,
}
impl Error {
    pub fn new(code: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: None,
            details: Box::new(Value::Null),
            rejected: None,
            effect: None,
        }
    }
}
impl Error {
    pub fn before_execution(mut self, retry: ToolRetry) -> Self {
        self.rejected = Some(retry);
        self
    }

    pub fn after_commit(mut self) -> Self {
        self.effect = Some(ToolEffect::Committed);
        self
    }

    pub fn explain(mut self, message: impl Into<String>, details: Value) -> Self {
        self.message = Some(message.into());
        self.details = Box::new(details);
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
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolEffectPolicy {
    ReadOnly,
    Idempotent,
    #[default]
    Effectful,
}

impl ToolEffectPolicy {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ReadOnly => "read_only",
            Self::Idempotent => "idempotent",
            Self::Effectful => "effectful",
        }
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub receipt: Option<ToolReceipt>,
}

impl Observation {
    /// Keep the tool's result fields available to the model, alongside the
    /// same execution facts that are persisted and projected to the clients.
    pub fn model_content(&self) -> Value {
        let mut content = self.output.content.clone();
        if let Some(receipt) = &self.receipt {
            if !content.is_object() || content.get("receipt").is_some() {
                content = serde_json::json!({"result": content});
            }
            content["receipt"] = serde_json::to_value(receipt).expect("serializable tool receipt");
        }
        content
    }
}
/// Counts output observed during a tool call without exposing its contents.
#[derive(Default)]
pub struct ToolProgress {
    output_bytes: AtomicU64,
    // Zero = no command facts supplied, one = pre-launch, two = spawned.
    command: AtomicU8,
    committed: AtomicBool,
    observe_effects: AtomicBool,
}

impl ToolProgress {
    pub fn record_output(&self, bytes: usize) {
        self.output_bytes.fetch_add(bytes as u64, Ordering::Relaxed);
    }

    pub fn output_bytes(&self) -> u64 {
        self.output_bytes.load(Ordering::Relaxed)
    }

    pub fn preparing_command(&self) {
        self.observe_effects();
        self.command.store(1, Ordering::Relaxed);
    }

    pub fn command_spawned(&self) {
        self.command.store(2, Ordering::Relaxed);
    }

    pub fn command_started(&self) -> Option<bool> {
        match self.command.load(Ordering::Relaxed) {
            1 => Some(false),
            2 => Some(true),
            _ => None,
        }
    }

    /// The provider's legacy `changed` flag describes activity, not a
    /// confirmed effect. Use observations recorded through this progress.
    pub fn observe_effects(&self) {
        self.observe_effects.store(true, Ordering::Relaxed);
    }

    pub fn needs_effect_observation(&self) -> bool {
        self.observe_effects.load(Ordering::Relaxed)
    }

    pub fn effect_committed(&self) {
        self.committed.store(true, Ordering::Relaxed);
    }

    pub fn has_committed_effect(&self) -> bool {
        self.committed.load(Ordering::Relaxed)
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
    /// Declares how recovery may safely retry an admitted call whose receipt
    /// was not persisted. The conservative default treats every mutating tool
    /// as effectful and every read-only tool as safe to repeat.
    fn effect_policy(&self) -> ToolEffectPolicy {
        if self.spec().mutates {
            ToolEffectPolicy::Effectful
        } else {
            ToolEffectPolicy::ReadOnly
        }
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
