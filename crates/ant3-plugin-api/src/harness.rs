//! Stable Harness backend contracts shared by native and external plugins.

use crate::{
    CancellationToken,
    tool::{Error, Observation},
};
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{sync::Arc, time::Duration};

pub const HARNESS_API_VERSION: &str = "1.0.0";

#[derive(Clone, Copy, Debug, Default, Serialize)]
pub struct HarnessCapabilities {
    pub session_resume: bool,
    pub cancellation: bool,
    pub timer_wait: bool,
    pub user_input: bool,
    pub model_selection: bool,
    pub tool_execution: bool,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct HarnessRequirements {
    pub session_resume: bool,
    pub cancellation: bool,
    pub timer_wait: bool,
    pub user_input: bool,
    pub model_selection: bool,
    pub tool_execution: bool,
}

impl HarnessRequirements {
    pub fn missing_from(self, capabilities: HarnessCapabilities) -> Vec<&'static str> {
        [
            (
                self.session_resume && !capabilities.session_resume,
                "session_resume",
            ),
            (
                self.cancellation && !capabilities.cancellation,
                "cancellation",
            ),
            (self.timer_wait && !capabilities.timer_wait, "timer_wait"),
            (self.user_input && !capabilities.user_input, "user_input"),
            (
                self.model_selection && !capabilities.model_selection,
                "model_selection",
            ),
            (
                self.tool_execution && !capabilities.tool_execution,
                "tool_execution",
            ),
        ]
        .into_iter()
        .filter_map(|(missing, name)| missing.then_some(name))
        .collect()
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct HarnessEvent {
    pub source: String,
    pub id: String,
    pub payload: Value,
}

#[derive(Clone)]
pub struct HarnessLimits {
    pub rounds: u32,
    pub tool_calls: u32,
    pub timeout: Duration,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct SessionCheckpoint {
    /// Non-history session metadata: format version and external Harness handles.
    pub header: Value,
    /// Number of immutable events already persisted before this checkpoint.
    pub events_from: usize,
    /// Only the sealed events appended since `events_from`.
    pub events: Vec<Value>,
}

#[async_trait]
pub trait HarnessSessionStore: Send + Sync {
    async fn load(&self, id: &str) -> crate::Result<Value>;
    async fn save(
        &self,
        id: &str,
        expected_revision: u64,
        checkpoint: &SessionCheckpoint,
    ) -> crate::Result<()>;
    async fn peer_context(&self, history: &[Value]) -> crate::Result<Option<Value>>;
    async fn operator_input(&self) -> crate::Result<Value>;
    async fn save_with_input(
        &self,
        id: &str,
        expected_revision: u64,
        checkpoint: &SessionCheckpoint,
        cursor: i64,
        closed: bool,
    ) -> crate::Result<bool>;
}

pub struct HarnessRequest {
    pub session_store: Arc<dyn HarnessSessionStore>,
    pub session_id: String,
    pub event: HarnessEvent,
    pub model: String,
    pub cancel: CancellationToken,
    pub limits: HarnessLimits,
    pub task_context: String,
    pub cache_scope: Option<String>,
    pub timer_wait: bool,
    pub user_input: bool,
    pub context: crate::model::ContextSettings,
    pub requirements: HarnessRequirements,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct HarnessReport {
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub wait: Value,
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub question: Value,
    pub run_id: String,
    pub output: Option<String>,
    pub error: Option<Error>,
    pub observations: Vec<Observation>,
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub usage: Value,
    #[serde(default)]
    pub generation_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub execution_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub metadata: Value,
}

#[async_trait]
pub trait HarnessBackend: Send + Sync {
    fn id(&self) -> &str;
    fn capabilities(&self) -> HarnessCapabilities;
    async fn execute(&self, request: HarnessRequest) -> crate::tool::Result<HarnessReport>;
}

pub fn invalid_report() -> Error {
    Error::new("invalid_harness_report")
}
