//! Host-independent collaboration dispatch contract.
use crate::model::{ModelInput, ModelReply};
use serde::Deserialize;
use serde_json::Value;

pub struct DeviceCandidate {
    pub device_id: String,
    pub capabilities: Value,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PresetSelection {
    pub preset_name: String,
    pub preset_version: String,
    pub reason: String,
    #[serde(skip)]
    pub evidence: Value,
}

pub struct ExecutionRequest {
    pub task_id: String,
    pub selection: PresetSelection,
}

pub enum RoutePlan {
    Execute(ExecutionRequest),
    Classify(ModelInput),
}

#[derive(Debug)]
pub struct OrchestrationError {
    pub status: u16,
    pub code: String,
}

impl OrchestrationError {
    pub fn new(status: u16, code: &str) -> Self {
        Self {
            status,
            code: code.into(),
        }
    }
}

pub type OrchestrationResult<T> = std::result::Result<T, OrchestrationError>;

/// A host collects live device facts and enforces authorization. An
/// orchestrator ranks eligible devices and submits execution requests using
/// its own coordination policy. The host owns execution and durable leases.
pub trait Orchestrator: Send + Sync {
    fn ordinary_tools(&self) -> Vec<Value>;

    fn filter_catalog(&self, task: &Value, catalog: &mut Vec<Value>);

    fn default_route(&self, task: &Value, available: bool) -> bool;

    fn select_device(
        &self,
        candidates: &[DeviceCandidate],
        requirements: &Value,
        key: &str,
    ) -> Option<String>;

    fn plan_preset(
        &self,
        task: &Value,
        catalog: &[Value],
        model_available: bool,
    ) -> OrchestrationResult<RoutePlan>;

    fn resolve_preset(
        &self,
        task_id: &str,
        reply: ModelReply,
        catalog: &[Value],
    ) -> OrchestrationResult<ExecutionRequest>;

    fn default_execution(
        &self,
        task_id: &str,
        name: &str,
        version: &str,
        catalog: &[Value],
        model_available: bool,
    ) -> OrchestrationResult<ExecutionRequest>;

    fn settle_run(&self, state: &str, report: Option<&Value>) -> RunDisposition;
}

/// A terminal Run's disposition. Unknown effects and provider failures are
/// explicitly distinguished from failures eligible for a fresh attempt.
pub struct RunDisposition {
    pub state: &'static str,
    pub error: String,
    pub model_failure: Option<String>,
    pub session_failure: bool,
    pub provider_unavailable: bool,
    pub retryable: bool,
}

/// Shared limits, role identities, and collaboration preferences form part of the Orchestrator host contract.
pub mod algorithms;
pub mod board;
pub mod collaboration;
pub mod energy;
pub mod limits;
pub mod messaging;
pub mod notes;
pub mod protocol;
pub mod roles;
pub mod traces;
