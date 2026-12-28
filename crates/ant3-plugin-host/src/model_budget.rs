//! Device-wide model usage checks applied at the central model wrapper.

use ant3_plugin_api::{
    model::{CapacityWait, CapacityWaitReason, ModelPurpose, TokenUsage},
    tool::{Error, Result},
};
use serde_json::json;
use std::sync::{Arc, LazyLock, RwLock};

#[derive(Clone, Debug)]
pub struct GlobalBudgetBlock {
    pub wake_at_ms: i64,
    pub used_tokens: i64,
    pub limit_tokens: i64,
    pub used_requests: i64,
    pub limit_requests: i64,
    pub window_seconds: i64,
    pub purpose: ModelPurpose,
}

impl GlobalBudgetBlock {
    fn details(&self) -> serde_json::Value {
        json!({
            "used_tokens": self.used_tokens,
            "limit_tokens": self.limit_tokens,
            "used_requests": self.used_requests,
            "limit_requests": self.limit_requests,
            "window_seconds": self.window_seconds,
            "purpose": self.purpose,
            "wake_at_ms": self.wake_at_ms,
        })
    }

    pub fn into_error(self, park_run: bool) -> Error {
        if park_run {
            let wait = CapacityWait {
                group: "global_budget".into(),
                reason: CapacityWaitReason::GlobalBudget,
                queued_at_ms: now_ms(),
                wake_at_ms: self.wake_at_ms,
            };
            let mut error = wait.into_error();
            if let Some(object) = error.details.as_object_mut() {
                object.insert("global_budget".into(), self.details());
            }
            error
        } else {
            Error::new("global_budget_exceeded").explain(
                "The device-wide model budget is exhausted for this window.",
                self.details(),
            )
        }
    }
}

pub trait BudgetReservation: Send {
    fn commit(self: Box<Self>, usage: Option<&TokenUsage>);
}

pub trait GlobalModelBudget: Send + Sync {
    fn check(&self, purpose: ModelPurpose) -> std::result::Result<(), GlobalBudgetBlock>;
    fn record(&self, purpose: ModelPurpose, usage: Option<&TokenUsage>);
    /// Atomically check budget and hold an in-flight slot until commit or drop.
    /// Default implementation falls back to non-reserving check + record.
    fn reserve(
        &self,
        purpose: ModelPurpose,
        estimated_tokens: i64,
    ) -> std::result::Result<Option<Box<dyn BudgetReservation>>, GlobalBudgetBlock> {
        let _ = estimated_tokens;
        self.check(purpose)?;
        Ok(None)
    }
}

static BUDGET: LazyLock<RwLock<Option<Arc<dyn GlobalModelBudget>>>> =
    LazyLock::new(|| RwLock::new(None));

pub fn configure_global_model_budget(budget: Option<Arc<dyn GlobalModelBudget>>) {
    if let Ok(mut guard) = BUDGET.write() {
        *guard = budget;
    }
}

pub(crate) fn check_global_budget(purpose: ModelPurpose, park_run: bool) -> Result<()> {
    let budget = BUDGET.read().ok().and_then(|guard| guard.clone());
    let Some(budget) = budget else {
        return Ok(());
    };
    budget
        .check(purpose)
        .map_err(|block| block.into_error(park_run))
}

pub(crate) fn record_global_budget(purpose: ModelPurpose, usage: Option<&TokenUsage>) {
    let budget = BUDGET.read().ok().and_then(|guard| guard.clone());
    if let Some(budget) = budget {
        budget.record(purpose, usage);
    }
}

/// Record an external executor turn in the device-wide model budget. Adapters
/// that can observe multiple internal calls should call this once per turn;
/// adapters without usage contribute one unknown-usage request attempt.
pub fn record_external_model_usage(purpose: ModelPurpose, usage: Option<&TokenUsage>) {
    record_global_budget(purpose, usage);
}

pub(crate) fn reserve_global_budget(
    purpose: ModelPurpose,
    estimated_tokens: i64,
    park_run: bool,
) -> Result<Option<Box<dyn BudgetReservation>>> {
    let budget = BUDGET.read().ok().and_then(|guard| guard.clone());
    let Some(budget) = budget else {
        return Ok(None);
    };
    budget
        .reserve(purpose, estimated_tokens)
        .map_err(|block| block.into_error(park_run))
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .and_then(|elapsed| i64::try_from(elapsed.as_millis()).ok())
        .unwrap_or_default()
}
