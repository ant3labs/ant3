pub mod api;
pub mod remote_worker;
mod bootstrap;
pub mod desktop_acp;
pub use bootstrap::{Daemon, Options, start, start_with_desktop_preferences, up, up_with_sharing};

pub type ServerResult<T> = Result<T, Box<dyn std::error::Error + Send + Sync>>;
pub use ant3_worker::check_harness;
pub use ant3_worker::{COLONY_ENVIRONMENT_MCP_FLAG, colony_environment_mcp};
