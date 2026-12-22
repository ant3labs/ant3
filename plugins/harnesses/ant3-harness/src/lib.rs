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
pub mod limits;
mod engine;
mod registry;
pub use engine::Ant;
pub use registry::Registry;
pub(crate) use registry::name;
pub use tokio_util::sync::CancellationToken;
pub use ant3_plugin_api::tool::{Call, Context, Error, Observation, Result, Tool, ToolOutput, ToolProgress, ToolSpec};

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
pub use ant3_plugin_api::model::{LiveOutput, ModelBackend as Model, ModelInput, ModelReply, TokenUsage, Turn};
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

/// Stable execution boundary for native and external Harness implementations.
///
/// The host owns run admission, authorization, persistence and cancellation.
/// A HarnessBackend owns the model/tool loop and returns the common Ant³
/// report shape. External ACP adapters can implement this trait without
/// changing Worker scheduling.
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
            (self.session_resume && !capabilities.session_resume, "session_resume"),
            (self.cancellation && !capabilities.cancellation, "cancellation"),
            (self.timer_wait && !capabilities.timer_wait, "timer_wait"),
            (self.user_input && !capabilities.user_input, "user_input"),
            (self.model_selection && !capabilities.model_selection, "model_selection"),
            (self.tool_execution && !capabilities.tool_execution, "tool_execution"),
        ]
        .into_iter()
        .filter_map(|(missing, name)| missing.then_some(name))
        .collect()
    }
}

pub struct HarnessRequest {
    pub registry: Registry,
    pub session_store: std::sync::Arc<dyn session::SessionStore>,
    pub session_id: String,
    pub event: InboundEvent,
    pub model: String,
    pub cancel: CancellationToken,
    pub limits: Limits,
    pub task_context: String,
    pub cache_scope: Option<String>,
    pub timer_wait: bool,
    pub user_input: bool,
    pub provider_managed_context: bool,
    pub compact_tool_history: bool,
    pub requirements: HarnessRequirements,
}

#[async_trait]
pub trait HarnessBackend: Send + Sync {
    fn id(&self) -> &str;
    fn capabilities(&self) -> HarnessCapabilities;
    async fn execute(&self, request: HarnessRequest) -> Result<Report>;
}

#[derive(Clone, Copy, Debug, Default)]
pub struct NativeHarnessBackend;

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

    async fn execute(&self, request: HarnessRequest) -> Result<Report> {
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
        let mut harness = Ant::new(request.registry, request.limits)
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
        harness
            .run_session(
                request.session_store.as_ref(),
                &request.session_id,
                request.event,
                &request.model,
                request.cancel,
            )
            .await
    }
}
