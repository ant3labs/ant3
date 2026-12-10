//! Limits enforced by the versioned plugin protocol.

pub const PROCESS_PLUGIN_DESCRIPTION_BYTES: usize = 8_000;
pub const PROCESS_PLUGIN_INSTRUCTIONS_BYTES: usize = 64 * 1024;
pub const PLUGIN_FRAME_BYTES: u64 = 128 * 1024;
pub const PLUGIN_FILES: usize = 128;
pub const PLUGIN_TOOLS: usize = 32;
pub const PLUGIN_SCHEMA_PROPERTIES: usize = 64;
pub const PLUGIN_SCHEMA_DEPTH: usize = 16;
pub const PLUGIN_SCHEMA_NODES: usize = 512;
