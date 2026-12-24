//! Ant³ — an ant-inspired, composable runtime for peer agents.
//!
//! Provider-, transport- and storage-independent execution with durable sessions.
//! The Rust package and import name are `ant3`; the execution API is [`Ant`].
//! Capabilities are trusted Rust components registered explicitly, not downloaded code.
pub mod context;
pub mod driver;
pub mod policy;
pub mod prompt;
pub(crate) mod prompts;
pub mod session;
pub mod skills;
pub mod trace;
pub mod transport;
pub mod work;

/// Return metadata for the built-in model-facing harness prompts.
pub fn prompt_catalog() -> serde_json::Value {
    prompts::catalog_value()
}
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::time::Duration;
mod engine;
pub mod limits;
mod registry;
pub use ant3_plugin_api::tool::{
    Call, Context, Error, Observation, Result, Tool, ToolExecution, ToolOutput, ToolProgress,
    ToolReceipt, ToolRetry, ToolSpec,
};
pub use engine::Ant;
pub use registry::Registry;
pub(crate) use registry::name;
pub use tokio_util::sync::CancellationToken;

#[derive(Clone, Serialize, Deserialize)]
pub struct InboundEvent {
    pub source: String,
    pub id: String,
    pub payload: Value,
}
#[derive(Clone)]
pub struct Request {
    pub task: String,
    pub text: String,
}
pub use ant3_plugin_api::model::{
    LiveOutput, ModelBackend as Model, ModelInput, ModelReply, TokenUsage, Turn,
};
pub trait Source: Send + Sync {
    fn name(&self) -> &str;
    fn decode(&self, event: &InboundEvent) -> Result<Request>;
}
#[derive(Clone)]
pub struct AgentProfile {
    pub name: String,
    pub instructions: String,
    pub tools: Vec<String>,
    pub required_tool: Option<String>,
    pub skills: Vec<String>,
}
#[derive(Clone, Serialize)]
pub struct Event {
    pub sequence: u32,
    pub kind: String,
    pub data: Value,
}
#[async_trait]
pub trait Observer: Send + Sync {
    async fn on_event(&self, context: &Context, event: &Event) -> Result<()>;
}
#[derive(Clone)]
pub struct Limits {
    pub rounds: u32,
    pub tool_calls: u32,
    pub timeout: Duration,
}
impl Default for Limits {
    fn default() -> Self {
        // 一轮真实的整理任务（查人、读技能、写人物、再核对）很容易超过十次
        // 工具调用；上限放得宽一些，超时与“停止”按钮负责兜住成本。
        Self {
            rounds: crate::limits::ENGINE_ROUNDS,
            tool_calls: crate::limits::ENGINE_TOOL_CALLS,
            timeout: Duration::from_secs(crate::limits::ENGINE_TIMEOUT_SECONDS),
        }
    }
}
pub use ant3_session::{TimerWait, UserQuestion};

#[derive(Clone, Serialize, Deserialize)]
pub struct Report {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wait: Option<TimerWait>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub question: Option<UserQuestion>,
    pub run_id: String,
    pub output: Option<String>,
    pub error: Option<Error>,
    pub observations: Vec<Observation>,
    /// Summed token usage across every model round of the turn.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage: Option<TokenUsage>,
    /// Wall time spent inside model calls, for the tokens-per-second reading.
    #[serde(default)]
    pub generation_ms: u64,
    /// Whole run, including tools, policies and context compaction.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub execution_ms: Option<u64>,
    /// Backend-specific non-secret details retained by the host when a
    /// backend exposes provider metadata such as an ACP stop reason.
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub metadata: Value,
}

use ant3_plugin_api::harness::{
    HarnessBackend, HarnessCapabilities, HarnessReport, HarnessRequest,
};

struct JsonSessionStore<'a> {
    store: &'a dyn ant3_plugin_api::harness::HarnessSessionStore,
}

#[async_trait]
impl session::SessionStore for JsonSessionStore<'_> {
    async fn load(&self, id: &str) -> Result<session::Session> {
        let value = self.store.load(id).await.map_err(Error::new)?;
        serde_json::from_value(value).map_err(|_| Error::new("session_storage"))
    }

    async fn save(
        &self,
        id: &str,
        expected_revision: u64,
        session: &session::Session,
    ) -> Result<()> {
        let value = serde_json::to_value(session).map_err(|_| Error::new("session_storage"))?;
        self.store
            .save(id, expected_revision, &value)
            .await
            .map_err(Error::new)
    }

    async fn peer_context(&self, history: &[Turn]) -> Result<Option<Value>> {
        let history = serde_json::to_value(history).map_err(|_| Error::new("session_storage"))?;
        let history = history.as_array().cloned().unwrap_or_default();
        self.store.peer_context(&history).await.map_err(Error::new)
    }

    async fn operator_input(&self) -> Result<session::OperatorInput> {
        let value = self.store.operator_input().await.map_err(Error::new)?;
        serde_json::from_value(value).map_err(|_| Error::new("session_storage"))
    }

    async fn save_with_input(
        &self,
        id: &str,
        expected_revision: u64,
        session: &session::Session,
        cursor: i64,
        closed: bool,
    ) -> Result<bool> {
        let value = serde_json::to_value(session).map_err(|_| Error::new("session_storage"))?;
        self.store
            .save_with_input(id, expected_revision, &value, cursor, closed)
            .await
            .map_err(Error::new)
    }
}

#[derive(Clone, Default)]
pub struct NativeHarnessBackend {
    registry: Registry,
}

impl NativeHarnessBackend {
    pub fn with_registry(registry: Registry) -> Self {
        Self { registry }
    }
}

#[async_trait]
impl HarnessBackend for NativeHarnessBackend {
    fn id(&self) -> &str {
        "ant3-harness"
    }

    fn capabilities(&self) -> HarnessCapabilities {
        HarnessCapabilities {
            session_resume: true,
            cancellation: true,
            timer_wait: true,
            user_input: true,
            model_selection: true,
            tool_execution: true,
        }
    }

    async fn execute(&self, request: HarnessRequest) -> Result<HarnessReport> {
        let capabilities = self.capabilities();
        let missing = request.requirements.missing_from(capabilities);
        if !missing.is_empty() {
            return Err(Error::new("harness_capability_unavailable").explain(
                "The selected HarnessBackend cannot satisfy this run's requirements.",
                serde_json::json!({
                    "backend": self.id(),
                    "missing": missing,
                }),
            ));
        }
        let mut harness = Ant::new(
            self.registry.clone(),
            Limits {
                rounds: request.limits.rounds,
                tool_calls: request.limits.tool_calls,
                timeout: request.limits.timeout,
            },
        )
        .with_task_context(request.task_context)
        .with_cache_scope(request.cache_scope.as_deref());
        if request.provider_managed_context {
            harness = harness.with_provider_managed_context();
        }
        if request.compact_tool_history {
            harness = harness.with_compact_tool_history();
        }
        if request.timer_wait {
            harness = harness.with_timer_wait();
        }
        if request.user_input {
            harness = harness.with_user_input();
        }
        let event = InboundEvent {
            source: request.event.source,
            id: request.event.id,
            payload: request.event.payload,
        };
        let store = JsonSessionStore {
            store: request.session_store.as_ref(),
        };
        let report = harness
            .run_session(
                &store,
                &request.session_id,
                event,
                &request.model,
                request.cancel,
            )
            .await?;
        serde_json::from_value(
            serde_json::to_value(report).map_err(|_| Error::new("harness_report_serialization"))?,
        )
        .map_err(|_| Error::new("harness_report_serialization"))
    }
}
