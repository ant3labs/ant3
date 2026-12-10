//! Preset configuration carried in API requests and persisted snapshots.
use crate::{PResult, PluginRef};
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Configuration {
    pub instructions: Option<String>,
    pub model: Option<ModelChoice>,
    pub agent: Option<AgentChoice>,
    // Stored as agent_only for compatibility with existing clients and snapshots.
    pub agent_only: bool,
    pub tools: Option<Vec<String>>,
    pub plugins: Option<Vec<PluginRef>>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelChoice {
    pub service: String,
    pub model: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgentChoice {
    pub executor: String,
    pub model: Option<String>,
    #[serde(default)]
    pub mcp_servers: Vec<Value>,
}

impl Configuration {
    pub fn use_external_agent(&self, harness_available: bool, agent_available: bool) -> bool {
        agent_available && (self.agent_only || !harness_available)
    }

    pub fn from_snapshot(snapshot: &Value) -> PResult<Self> {
        snapshot
            .get("configuration")
            .cloned()
            .map(serde_json::from_value)
            .transpose()
            .map(|value| value.unwrap_or_default())
            .map_err(Into::into)
    }
}
