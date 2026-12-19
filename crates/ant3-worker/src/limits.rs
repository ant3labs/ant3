//! Limits for external execution and local commands.

pub const ACP_SESSIONS_PER_RUN: usize = 16;
pub const ACP_PROMPT_BYTES: usize = 1024 * 1024;
pub const ACP_TURN_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(3_600);
pub const ACP_FRAME_BYTES: u64 = 8 * 1024 * 1024;
pub const ACP_OUTPUT_BYTES: usize = 256 * 1024;
pub const COMMAND_OUTPUT_BYTES: usize = 512 * 1024;
pub const COMMAND_IDLE_SECONDS: u64 = 300;
pub const COMMAND_TIMEOUT_SECONDS: u64 = 1800;
pub const COMMAND_MAX_SECONDS: u64 = 3600;
