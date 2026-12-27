//! Generic action invocation contract for background contributions and hooks.
use crate::{CancellationToken, Result};
use async_trait::async_trait;
use serde_json::Value;

#[derive(Clone, Debug)]
pub struct ActionContext {
    pub plugin_id: String,
    pub action: String,
    pub job_id: Option<String>,
    pub trigger: String,
    pub idempotency_key: String,
    pub now_ms: i64,
    pub input: Value,
    pub cancel: CancellationToken,
}

#[async_trait]
pub trait ActionHandler: Send + Sync {
    async fn call(&self, context: ActionContext) -> Result<Value>;
}
