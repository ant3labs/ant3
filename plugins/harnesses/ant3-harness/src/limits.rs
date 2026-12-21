//! Limits for the standalone execution engine.

pub const CONTEXT_WINDOW_TOKENS: usize = 128_000;
pub const CONTEXT_TRIGGER_PERCENT: usize = 80;
pub const CONTEXT_TARGET_PERCENT: usize = 60;
pub const CONTEXT_SUMMARY_TOKENS: usize = 8_192;
pub const CONTEXT_OUTPUT_RESERVE_TOKENS: usize = 8_192;
pub const CONTEXT_KEEP_RECENT_EXCHANGES: usize = 2;
pub const ENGINE_ROUNDS: u32 = 256;
pub const ENGINE_TOOL_CALLS: u32 = 1_024;
pub const ENGINE_TIMEOUT_SECONDS: u64 = 3_600;
pub const RUN_WAIT_MIN_SECONDS: i64 = 5;
pub const RUN_WAIT_REASON_CHARS: usize = 240;
pub const RUN_WAIT_MAX_SECONDS: i64 = 7 * 24 * 60 * 60;

pub const TRACE_EVENT_CAPACITY: usize = 50_000;
