//! Limits for installing and running plugin processes.

pub const PLUGIN_PROGRESS_BYTES: usize = 2_000;
pub const PLUGIN_PACKAGE_BYTES: usize = 32 * 1024 * 1024;
pub const PLUGIN_MANIFEST_BYTES: u64 = 512 * 1024;
pub const PLUGIN_PROGRESS_COUNT: usize = 64;
pub const PLUGIN_CONCURRENT_PROCESSES: usize = 8;
pub const PLUGIN_SLOT_TIMEOUT_SECONDS: u64 = 2;
