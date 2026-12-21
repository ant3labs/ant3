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
use std::sync::Arc;

pub const HARNESS_API_VERSION: &str = "1.0.0";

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
}

#[async_trait]
pub trait HarnessBackend: Send + Sync {
    fn id(&self) -> &str;

    async fn execute(&self, request: HarnessRequest) -> Result<Report>;
}

#[derive(Clone, Copy, Debug, Default)]
pub struct NativeHarnessBackend;

#[async_trait]
impl HarnessBackend for NativeHarnessBackend {
    fn id(&self) -> &str {
        "ant3-harness"
    }

    async fn execute(&self, request: HarnessRequest) -> Result<Report> {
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
