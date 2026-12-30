//! Limits for the standalone execution engine.

pub const ENGINE_ROUNDS: u32 = 256;
pub const ENGINE_TOOL_CALLS: u32 = 1_024;
pub const ENGINE_TIMEOUT_SECONDS: u64 = 3_600;
pub use crate::control::{RUN_WAIT_MAX_SECONDS, RUN_WAIT_MIN_SECONDS, RUN_WAIT_REASON_CHARS};

pub const TRACE_EVENT_CAPACITY: usize = 50_000;
