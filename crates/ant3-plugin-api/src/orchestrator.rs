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

/// Shared limits that form part of the Orchestrator host contract.
pub mod limits {
    // Shared orchestration limits used by host and orchestrator implementations.
    pub const BOARD_ACTIVE_ROOTS: usize = 256;
    pub const DEFAULT_MAX_CONCURRENT_RUNS: usize = 16;
    pub const MAX_CONCURRENT_RUNS: usize = 256;
    pub const DEFAULT_MAX_AGENTS_PER_ROOT: usize = 4;
    pub const MAX_AGENTS_PER_ROOT: usize = 16;
    pub const BOARD_SPLIT_DEPTH: usize = 6;
    pub const BOARD_SPLIT_CHILDREN: usize = 128;
    pub const REWORK_CHAIN_LIMIT: usize = 8;
    pub const REWORK_COOLDOWN_BASE_MS: i64 = 60_000;
    pub const REWORK_COOLDOWN_MAX_MS: i64 = 900_000;
    pub const SELF_SELECT_POOL_DEFAULT: usize = 16;
    pub const SELF_SELECT_POOL_MAX: usize = 256;
    pub const POOR_PRESET_FAILURES: u32 = 3;
    pub const TRACE_HALF_LIFE_MS: i64 = 30 * 60 * 1000;
    pub const TRACE_MAX_STRENGTH: f64 = 100.0;
    pub const TRACE_PERCEPTION_THRESHOLD: f64 = 1.0;
    pub const TRACE_MAX_HALF_LIFE_MINUTES: i64 = 1_440;
    pub const TRACE_STRENGTH_CONFIG_MAX: f64 = 10_000.0;
    pub const AUDIT_AUTO_REWORKS: usize = 4;
    pub const AUDIT_EVIDENCE_PAGE_CHARS: usize = 24_000;
    pub const AUDIT_DEADLINE_MS: i64 = 900_000;
    pub const AUDIT_ATTEMPTS: i64 = 8;
    pub const BOARD_NOTES_PER_ROOT: usize = 256;
    pub const BOARD_NOTES_PER_RUN: usize = 32;
    pub const BOARD_TRACES_PER_ROOT: usize = 8_192;
    pub const BOARD_TRACES_PER_RUN: usize = 512;
    pub const TITLE_GENERATION_INPUT_BYTES: usize = 8_000;
    pub const TASK_TITLE_BYTES: usize = 512;
    pub const TASK_INSTRUCTIONS_BYTES: usize = 128 * 1024;
    pub const TASK_ACCEPTANCE_BYTES: usize = 64 * 1024;
    pub const TASK_REVIEW_FEEDBACK_BYTES: usize = 64 * 1024;
    pub const TASK_REPLY_BYTES: usize = 64 * 1024;
    pub const ROUTING_REASON_BYTES: usize = 2_000;
    pub const TASK_PROGRESS_BYTES: usize = 8_000;
    pub const BOARD_NOTE_BYTES: usize = 16 * 1024;
    pub const BOARD_NOTE_SUPPORT: usize = 16;
    pub const BOARD_TRACE_NOTE_BYTES: usize = 2_000;
    pub const AUDIT_EVIDENCE_BYTES: usize = 256 * 1024;
    pub const AUDIT_INPUT_BYTES: usize = 2 * 1024 * 1024;
    pub const REWORK_FEEDBACK_CONTEXT_BYTES: usize = TASK_REVIEW_FEEDBACK_BYTES;
    pub const AUDIT_REASON_BYTES: usize = 8_000;
    pub const AGENT_MESSAGE_BYTES: usize = 32 * 1024;
    pub const MESSAGE_DISPOSITION_BYTES: usize = 16 * 1024;
    pub const MESSAGES_PER_RUN: i64 = 512;
    pub const MESSAGE_CAUSAL_DEPTH: i64 = 64;
    pub const MESSAGES_PENDING_TOTAL: i64 = 16_384;
    pub const MESSAGES_PENDING_PER_RECIPIENT: i64 = 512;
    pub const MESSAGES_PER_CORRELATION: i64 = 4_096;
    pub const ENERGY_DEFAULT: i64 = 100_000_000;
    pub const ENERGY_MAX: i64 = 1_000_000_000_000;
    pub const ENERGY_RESERVE: i64 = 0;
    pub const ENERGY_UNKNOWN_COST: i64 = 1_500;
    pub const ENERGY_ACCEPT_REFUND: i64 = 4_000;
    pub const ENERGY_COMPLETE_REFUND: i64 = 500;
    pub const ENERGY_ADJUSTMENT_MAX: i64 = 1_000_000;
    pub const CONVERSATION_RECENT_TURNS: usize = 12;
    pub const CONVERSATION_OLDER_EXCERPTS: usize = 24;
    pub const CONVERSATION_PROMPT_BYTES: usize = 96_000;
    pub const REWORK_PREVIOUS_OUTPUT_BYTES: usize = 32_000;
    pub const BOARD_TOOL_PAGE: usize = 64;
    pub const BOARD_RESULT_PAGE_CHARS: usize = 64_000;
    pub const BOARD_RESULT_DEFAULT_PAGE_CHARS: usize = 16_000;
    pub const BOARD_RECENT_REVIEWS: usize = 64;
    pub const BOARD_SNAPSHOT_ROOTS: usize = 400;
    pub const MESSAGE_DEFAULT_PAGE: usize = 50;
    pub const MESSAGE_MAX_PAGE: usize = 400;

    pub const CHECKPOINT_BODY_BYTES: usize = 2 * 1024 * 1024;
}
