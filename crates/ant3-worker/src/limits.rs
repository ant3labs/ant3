//! Limits for external execution and local commands.

pub const COMMAND_OUTPUT_BYTES: usize = 512 * 1024;
pub const COMMAND_IDLE_SECONDS: u64 = 300;
pub const COMMAND_TIMEOUT_SECONDS: u64 = 1800;
pub const COMMAND_MAX_SECONDS: u64 = 3600;
