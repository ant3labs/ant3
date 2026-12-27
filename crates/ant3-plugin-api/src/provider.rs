//! Shared contracts for capability providers hosted by the daemon.
use crate::Result;
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ProviderKind {
    Automation,
    Memory,
    Knowledge,
    Observer,
    Integration,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PluginConfigSchema {
    #[serde(default)]
    pub page: Option<String>,
    #[serde(default)]
    pub schema: Value,
}

/// Lifecycle contract shared by background and domain providers.
///
/// Domain operations are added by specialized provider traits while the host
/// keeps ownership of lifecycle, authorization and persistence.
pub trait Provider: Send + Sync {
    fn start(&self) -> Result<()> {
        Ok(())
    }

    fn stop(&self) -> Result<()> {
        Ok(())
    }
}
