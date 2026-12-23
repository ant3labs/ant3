pub mod api;
pub mod sharing;
mod bootstrap;
pub mod desktop_acp;
pub mod remote_worker;
mod workspace_root;
pub use workspace_root::workspace_setting;
pub use bootstrap::{
    Daemon, Options, Startup, start, start_with_desktop_preferences, up, up_with_sharing,
    up_with_sharing_report, up_with_sharing_until,
};

pub type ServerResult<T> = Result<T, Box<dyn std::error::Error + Send + Sync>>;
pub use ant3_platform::worker_runtime::check_harness;
pub use ant3_platform::worker_runtime::{COLONY_ENVIRONMENT_MCP_FLAG, colony_environment_mcp};

pub use ant3_platform::settings::tuning;

pub use api::workshop::configure_workshop;

pub mod limits;
pub mod contracts;
