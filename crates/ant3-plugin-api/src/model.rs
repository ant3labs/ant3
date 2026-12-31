//! Models and the typed model invocation contract shared with Harnesses.
use crate::{
    CancellationToken,
    tool::{Call, Error, Observation, Result, ToolSpec},
};
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::sync::{
    Mutex,
    atomic::{AtomicBool, AtomicU64, Ordering},
};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelSpeed {
    #[default]
    Standard,
    Fast,
}

impl ModelSpeed {
    pub fn supports_fast(protocol: &str) -> bool {
        matches!(protocol, "openai-compatible" | "openai-responses")
    }
}

#[derive(Debug, Clone)]
pub struct ModelSelection {
    pub model: String,
    pub activate: bool,
    pub reasoning_effort: Option<String>,
    pub speed: Option<ModelSpeed>,
    pub clear_reasoning_effort: bool,
    pub clear_speed: bool,
}

impl<'de> Deserialize<'de> for ModelSelection {
    fn deserialize<D>(deserializer: D) -> std::result::Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Raw {
            model: String,
            #[serde(default)]
            activate: bool,
            #[serde(default, deserialize_with = "present_value")]
            reasoning_effort: Option<serde_json::Value>,
            #[serde(default, deserialize_with = "present_value")]
            speed: Option<serde_json::Value>,
        }
        fn present_value<'de, D>(
            deserializer: D,
        ) -> std::result::Result<Option<serde_json::Value>, D::Error>
        where
            D: serde::Deserializer<'de>,
        {
            serde_json::Value::deserialize(deserializer).map(Some)
        }
        let raw = Raw::deserialize(deserializer)?;
        let clear_reasoning_effort =
            matches!(raw.reasoning_effort, Some(serde_json::Value::Null));
        let clear_speed = matches!(raw.speed, Some(serde_json::Value::Null));
        fn parse_optional<T: serde::de::DeserializeOwned>(
            value: Option<serde_json::Value>,
        ) -> std::result::Result<Option<T>, serde_json::Error> {
            match value {
                None | Some(serde_json::Value::Null) => Ok(None),
                Some(value) => serde_json::from_value(value).map(Some),
            }
        }
        Ok(Self {
            model: raw.model,
            activate: raw.activate,
            reasoning_effort: parse_optional(raw.reasoning_effort)
                .map_err(serde::de::Error::custom)?,
            speed: parse_optional(raw.speed).map_err(serde::de::Error::custom)?,
            clear_reasoning_effort,
            clear_speed,
        })
    }
}

#[derive(Debug, Clone, thiserror::Error)]
#[error("{code}")]
pub struct ModelServiceError {
    pub status: u16,
    pub code: String,
}
impl ModelServiceError {
    fn unsupported() -> Self {
        Self {
            status: 400,
            code: "model_service_operation_unsupported".into(),
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FailureKind {
    Capacity,
    RateLimit,
    InputLimit,
    OutputLimit,
    Incomplete,
    Transport,
    Authentication,
    Permission,
    Policy,
    Configuration,
    RequestRejected,
}

impl FailureKind {
    pub fn from_error(error: &Error) -> Option<Self> {
        Self::from_details(&error.details)
    }

    pub fn from_details(details: &Value) -> Option<Self> {
        serde_json::from_value(details.get("model_failure")?.clone()).ok()
    }

    pub fn can_resume(self) -> bool {
        matches!(
            self,
            Self::Capacity
                | Self::RateLimit
                | Self::Incomplete
                | Self::OutputLimit
                | Self::Transport
        )
    }
}

pub const DEFAULT_EXECUTION_SLOTS: usize = 16;
pub const MAX_EXECUTION_SLOTS: usize = 256;

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CapacitySettings {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_concurrent: Option<usize>,
}

impl CapacitySettings {
    pub fn is_valid(&self) -> bool {
        self.group
            .as_deref()
            .is_none_or(crate::identity::valid_name)
            && self
                .max_concurrent
                .is_none_or(|limit| (1..=MAX_EXECUTION_SLOTS).contains(&limit))
    }
}

#[derive(Clone, Copy, Debug, Default, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelPurpose {
    #[default]
    Execution,
    Summary,
    Routing,
    Title,
    Learning,
    Compaction,
    Probe,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CapacityWaitReason {
    Queue,
    Cooldown,
    GlobalBudget,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct CapacityWait {
    pub group: String,
    pub reason: CapacityWaitReason,
    pub queued_at_ms: i64,
    pub wake_at_ms: i64,
}

impl CapacityWait {
    pub const ERROR_CODE: &str = "model_capacity_wait";

    pub fn into_error(self) -> Error {
        Error::new(Self::ERROR_CODE).explain("Model rate limited", json!(self))
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct CapacityAdmission {
    pub group: String,
    pub scope: String,
    pub purpose: ModelPurpose,
    pub queued_ms: u64,
    pub in_flight: usize,
    pub limit: usize,
    pub total_in_flight: usize,
    pub total_limit: usize,
}

#[derive(Clone, Debug, Serialize)]
pub struct TransportAttempt {
    pub sent_at_ms: u64,
    pub first_output_ms: Option<u64>,
    pub http_status: Option<u16>,
    #[serde(skip)]
    started: Instant,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ContextSettings {
    pub default_window_tokens: usize,
    pub trigger_percent: usize,
    pub target_percent: usize,
    pub summary_tokens: usize,
    pub output_reserve_tokens: usize,
    pub keep_recent_exchanges: usize,
    /// Safety multiplier applied to byte/3 input estimates for capacity checks.
    pub estimate_safety_percent: usize,
}
impl Default for ContextSettings {
    fn default() -> Self {
        Self {
            default_window_tokens: 128_000,
            trigger_percent: 80,
            target_percent: 60,
            summary_tokens: 8_192,
            output_reserve_tokens: 8_192,
            keep_recent_exchanges: 2,
            estimate_safety_percent: 110,
        }
    }
}
impl ContextSettings {
    pub fn validate(&self) -> Result<()> {
        if self.default_window_tokens == 0
            || self.default_window_tokens > 100_000_000
            || self.summary_tokens == 0
            || self.keep_recent_exchanges == 0
            || self.target_percent == 0
            || self.target_percent >= self.trigger_percent
            || self.trigger_percent >= 100
            || self.output_reserve_tokens >= self.default_window_tokens
            || self.summary_tokens > self.output_reserve_tokens
            || self.summary_tokens >= self.default_window_tokens * self.target_percent / 100
            || !(100..=200).contains(&self.estimate_safety_percent)
            || self.default_window_tokens * self.trigger_percent / 100
                > self
                    .default_window_tokens
                    .saturating_sub(self.output_reserve_tokens)
        {
            return Err(Error::new("invalid_context_settings"));
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct RunBudgetSettings {
    /// Wall-clock budget from first dispatch. Zero disables the limit.
    pub wall_clock_seconds: i64,
    /// Maximum model rounds across all deliveries of one Run. Zero disables.
    pub max_rounds: i64,
    /// Maximum tool calls across all deliveries of one Run. Zero disables.
    pub max_tool_calls: i64,
    /// Maximum reported input+output tokens for one Run. Zero disables.
    pub max_tokens: i64,
    /// Stall watchdog threshold in seconds. Zero disables.
    pub no_progress_seconds: i64,
    /// Emit one advisory event when usage reaches this percent of a limit.
    pub soft_percent: i64,
}

impl Default for RunBudgetSettings {
    fn default() -> Self {
        Self {
            wall_clock_seconds: 86_400,
            max_rounds: 2_048,
            max_tool_calls: 8_192,
            max_tokens: 0,
            no_progress_seconds: 900,
            soft_percent: 80,
        }
    }
}

impl RunBudgetSettings {
    pub fn validate(&self) -> bool {
        (0..=31_536_000).contains(&self.wall_clock_seconds)
            && (0..=1_000_000).contains(&self.max_rounds)
            && (0..=10_000_000).contains(&self.max_tool_calls)
            && (0..=1_000_000_000_000).contains(&self.max_tokens)
            && (0..=86_400).contains(&self.no_progress_seconds)
            && (1..=99).contains(&self.soft_percent)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct GlobalBudgetSettings {
    /// Maximum reported input+output tokens across all model calls in the
    /// sliding window. Zero disables the token cap.
    pub max_tokens: i64,
    /// Maximum model request attempts in the sliding window, including calls
    /// whose provider did not report usage. Zero disables the request cap.
    pub max_requests: i64,
    /// Sliding window length in seconds for the device-wide model budget.
    pub window_seconds: i64,
}

impl Default for GlobalBudgetSettings {
    fn default() -> Self {
        Self {
            max_tokens: 0,
            max_requests: 0,
            window_seconds: 86_400,
        }
    }
}

impl GlobalBudgetSettings {
    pub fn validate(&self) -> bool {
        (0..=1_000_000_000_000_000).contains(&self.max_tokens)
            && (0..=100_000_000).contains(&self.max_requests)
            && (1..=31_536_000).contains(&self.window_seconds)
    }
}

/// Raw per-model limits reported by model adapters. The harness derives the
/// effective context budget from these values and host settings.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ModelContextLimits {
    pub window_tokens: Option<usize>,
    pub max_output_tokens: Option<usize>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TokenUsage {
    pub input: u64,
    pub output: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cached_input: Option<u64>,
}
#[derive(Clone, Serialize, Deserialize)]
pub struct ModelReply {
    #[serde(default)]
    pub usage: Option<TokenUsage>,
    pub text: String,
    pub calls: Vec<Call>,
    pub continuation: Value,
    /// Reasoning the provider streamed alongside the reply, when the model
    /// exposes one. Owned by the surface that shows it; never replayed as a
    /// message and never sent back to the model.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning: Option<String>,
}
#[derive(Clone, Serialize, Deserialize)]
pub enum Turn {
    User(String),
    /// Host-selected model-visible metadata, logged alongside its user message.
    Context(Value),
    Assistant(ModelReply),
    Tools(Vec<Observation>),
}
#[derive(Clone, Serialize, Deserialize)]
pub struct ModelInput {
    pub system: String,
    pub text: String,
    pub tools: Vec<ToolSpec>,
    pub turns: Vec<Turn>,
}
#[async_trait]
pub trait ModelBackend: Send + Sync {
    fn context_limits(&self) -> ModelContextLimits {
        ModelContextLimits::default()
    }
    /// Non-secret adapter identity/settings for request reconstruction and Trace.
    fn metadata(&self) -> Value {
        Value::Null
    }
    /// Stable capacity identity for invocations into a shared service.
    fn capacity_group(&self) -> Option<&str> {
        None
    }
    /// `live` receives provider deltas as they arrive, so an interrupted call
    /// still has a durable prefix. Adapters that do not stream ignore it.
    async fn complete(
        &self,
        input: ModelInput,
        live: &LiveOutput,
        cancel: CancellationToken,
    ) -> Result<ModelReply>;

    async fn complete_streamed(
        &self,
        input: ModelInput,
        live: &LiveOutput,
        cancel: CancellationToken,
    ) -> Result<ModelReply> {
        self.complete(input, live, cancel).await
    }

    async fn discover_models(&self) -> std::result::Result<Vec<String>, ModelServiceError> {
        Err(ModelServiceError::unsupported())
    }

    async fn test_connection(&self) -> std::result::Result<(), ModelServiceError> {
        Err(ModelServiceError::unsupported())
    }
}
/// Live output of one model call. Adapters append provider deltas as they
/// arrive and the harness keeps them, so text the user already read is not
/// lost when a run is cancelled or times out. Called once per streamed
/// fragment: implementations must not do durable work here.
#[derive(Default)]
pub struct LiveOutput {
    activity: AtomicU64,
    text: Mutex<String>,
    reasoning: Mutex<String>,
    internal: bool,
    max_output_tokens: Option<u64>,
    metadata: Mutex<Value>,
    purpose: Option<ModelPurpose>,
    admission: Mutex<Option<CapacityAdmission>>,
    attempts: Mutex<Vec<TransportAttempt>>,
    sent_requests: AtomicU64,
    observing_first_output: AtomicBool,
}
impl LiveOutput {
    /// Record usage and transport facts without model text, request bodies or credentials.
    pub fn attempt_record(
        &self,
        id: &str,
        model: &Value,
        admission: Option<CapacityAdmission>,
        result: &Result<ModelReply>,
    ) -> Option<Value> {
        let transport = self.take_transport_attempts();
        if transport.is_empty() && admission.is_none() {
            return None;
        }
        let cache = self.metadata();
        let error = result.as_ref().err();
        Some(json!({
            "attempt_id":id,"model":model["model"],"protocol":model["protocol"],
            "purpose":admission.as_ref().map(|entry| entry.purpose).or(self.purpose()),
            "request_index":cache["request_index"],"cache_phase":cache["cache_phase"],
            "admission":admission,"transport":transport,
            "usage":result.as_ref().ok().and_then(|reply| reply.usage.as_ref()),
            "error":error.map(|error| &error.code),"model_failure":error.and_then(FailureKind::from_error),
        }))
    }

    pub fn request_sent(&self) {
        self.sent_requests.fetch_add(1, Ordering::Relaxed);
        if let Ok(mut attempts) = self.attempts.lock() {
            attempts.push(TransportAttempt {
                sent_at_ms: SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_millis() as u64,
                first_output_ms: None,
                http_status: None,
                started: Instant::now(),
            });
            self.observing_first_output.store(true, Ordering::Relaxed);
        }
    }

    pub fn response_status(&self, status: u16) {
        if let Some(attempt) = self.attempts.lock().unwrap().last_mut() {
            attempt.http_status = Some(status);
        }
    }

    pub fn first_output(&self) {
        if self.observing_first_output.swap(false, Ordering::Relaxed)
            && let Some(attempt) = self.attempts.lock().unwrap().last_mut()
        {
            attempt.first_output_ms = Some(attempt.started.elapsed().as_millis() as u64);
        }
    }

    pub fn waiting_for_first_output(&self) -> bool {
        self.observing_first_output.load(Ordering::Relaxed)
    }

    pub fn take_transport_attempts(&self) -> Vec<TransportAttempt> {
        self.observing_first_output.store(false, Ordering::Relaxed);
        std::mem::take(&mut *self.attempts.lock().unwrap())
    }
    pub fn with_purpose(mut self, purpose: ModelPurpose) -> Self {
        self.purpose = Some(purpose);
        self
    }

    pub fn purpose(&self) -> Option<ModelPurpose> {
        self.purpose
    }

    pub fn record_admission(&self, admission: CapacityAdmission) {
        if let Ok(mut slot) = self.admission.lock() {
            *slot = Some(admission);
        }
    }

    pub fn take_admission(&self) -> Option<CapacityAdmission> {
        self.admission.lock().ok()?.take()
    }
    /// Internal model work must not publish text or reasoning to a chat surface.
    pub fn internal() -> Self {
        Self {
            internal: true,
            ..Self::default()
        }
    }
    pub fn metadata(&self) -> Value {
        self.metadata
            .lock()
            .map(|value| value.clone())
            .unwrap_or_default()
    }
    pub fn set_metadata(&self, value: Value) {
        if let Ok(mut metadata) = self.metadata.lock() {
            *metadata = value;
        }
    }
    pub fn is_internal(&self) -> bool {
        self.internal
    }
    pub fn with_max_output_tokens(mut self, tokens: u64) -> Self {
        self.max_output_tokens = Some(tokens);
        self
    }
    pub fn max_output_tokens(&self) -> Option<u64> {
        self.max_output_tokens
    }
    /// Monotonic generation activity. Never exposes model text or tool arguments.
    pub fn activity(&self) -> u64 {
        self.activity.load(Ordering::Relaxed)
    }
    pub fn record_fragment(&self, delta: &str) {
        if !delta.is_empty() {
            if self.observing_first_output.load(Ordering::Relaxed) {
                self.first_output();
            }
            self.activity
                .fetch_add(delta.len() as u64, Ordering::Relaxed);
        }
    }
    pub fn text(&self, delta: &str) {
        self.record_fragment(delta);
        if let Ok(mut out) = self.text.lock() {
            out.push_str(delta);
        }
    }
    pub fn reasoning(&self, delta: &str) {
        self.record_fragment(delta);
        if let Ok(mut out) = self.reasoning.lock() {
            out.push_str(delta);
        }
    }
    pub fn text_so_far(&self) -> String {
        self.text.lock().map(|t| t.clone()).unwrap_or_default()
    }
    pub fn reasoning_so_far(&self) -> String {
        self.reasoning.lock().map(|r| r.clone()).unwrap_or_default()
    }
    /// Count of requests actually handed to the transport. Used to distinguish
    /// dropped in-flight calls from pre-send queue/preflight errors.
    pub fn sent_request_count(&self) -> u64 {
        self.sent_requests.load(Ordering::Relaxed)
    }
    pub fn partial_output_tokens(&self) -> u64 {
        let text = self.text.lock().map(|t| t.len()).unwrap_or_default();
        let reasoning = self.reasoning.lock().map(|r| r.len()).unwrap_or_default();
        u64::try_from(text.saturating_add(reasoning).div_ceil(3)).unwrap_or(u64::MAX)
    }
    pub fn reset(&self) {
        if let Ok(mut text) = self.text.lock() {
            text.clear();
        }
        if let Ok(mut reasoning) = self.reasoning.lock() {
            reasoning.clear();
        }
    }
    /// The prefix no reply reported, or nothing when the provider produced no
    /// text at all. The continuation is absent because the call never finished.
    pub fn unfinished(&self) -> Option<ModelReply> {
        let text = self.text_so_far();
        if text.is_empty() {
            return None;
        }
        let reasoning = self.reasoning.lock().map(|r| r.clone()).unwrap_or_default();
        Some(ModelReply {
            usage: None,
            text,
            calls: vec![],
            continuation: Value::Null,
            reasoning: (!reasoning.is_empty()).then_some(reasoning),
        })
    }
}
