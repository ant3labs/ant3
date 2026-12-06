pub mod api;
mod bootstrap;
pub use bootstrap::{Daemon, Options, start, up, up_with_sharing};

pub type ServerResult<T> = Result<T, Box<dyn std::error::Error + Send + Sync>>;
pub mod mcp;

pub use ant3_platform::presets::{AgentChoice, Configuration as PresetConfiguration, ModelChoice};
pub use ant3_domain::{AntKind, PluginRef};
