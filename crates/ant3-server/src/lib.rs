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
pub async fn check_harness(
    workspace: Option<&std::path::Path>,
) -> ServerResult<std::path::PathBuf> {
    let store = ant3_platform::store::Store::memory()
        .map_err(|error| format!("could not initialize Harness storage: {}", error.1))?;
    ant3_worker::check_harness(ant3_worker::Host::new(std::sync::Arc::new(store)), workspace)
        .await
}
pub use ant3_worker::{COLONY_ENVIRONMENT_MCP_FLAG, colony_environment_mcp};

pub use ant3_platform::settings::tuning;

pub use api::workshop::configure_workshop;

pub mod limits;
pub mod contracts;
