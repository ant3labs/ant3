//! Stable execution boundary for native and external Harness implementations.
//!
//! The host owns run admission, authorization, persistence and cancellation.
//! A HarnessBackend owns the model/tool loop and returns the common Ant³
//! report shape. External ACP adapters can implement this trait in a later
//! stage without changing Worker scheduling.

use ant3::{
    session::SessionStore, Ant, CancellationToken, InboundEvent, Limits, Registry, Report, Result,
};
use async_trait::async_trait;
use serde::Serialize;
use serde_json::json;
use std::sync::Arc;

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
    fn missing_from(self, capabilities: HarnessCapabilities) -> Vec<&'static str> {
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
    pub session_store: Arc<dyn SessionStore>,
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
            return Err(ant3::Error::new("harness_capability_unavailable")
                .explain("The selected HarnessBackend cannot satisfy this run's requirements.", json!({
                    "backend": self.id(),
                    "missing": missing,
                })));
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
