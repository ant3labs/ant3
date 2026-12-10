pub mod api;
mod bootstrap;
pub mod desktop_acp;
pub use bootstrap::{Daemon, Options, start, start_with_desktop_preferences, up, up_with_sharing};

pub type ServerResult<T> = Result<T, Box<dyn std::error::Error + Send + Sync>>;
pub mod mcp;
pub use ant3_worker::check_harness;
pub use ant3_worker::{COLONY_ENVIRONMENT_MCP_FLAG, colony_environment_mcp};

pub use ant3_platform::presets::{AgentChoice, Configuration as PresetConfiguration, ModelChoice};
pub use ant3_platform::settings::{AntPermissions, ExecutionPermissions};
pub use ant3_domain::{AntKind, PluginRef, limits};
