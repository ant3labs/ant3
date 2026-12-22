//! HTTP request and multipart limits.
pub const TASK_MULTIPART_JSON_BYTES: usize = 2 * 1024 * 1024;
pub const HTTP_JSON_BYTES: usize = 2 * 1024 * 1024;
pub const TASK_MULTIPART_OVERHEAD_BYTES: usize = TASK_MULTIPART_JSON_BYTES + 128 * 1024;
