//! Preset configuration carried in API requests and persisted snapshots.
use crate::{AntKind, PResult, PluginRef, permissions::ExecutionPermissions};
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
    #[serde(skip_serializing_if = "Option::is_none")]
    pub skills: Option<Vec<String>>,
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
    pub const WORKSPACE_TOOLS: &'static [&'static str] = &["read", "write", "edit", "bash"];

    pub(crate) fn workspace_tool(name: &str) -> Option<&str> {
        match name {
            "platform.workspace.read" | "find" | "grep" | "platform.workspace.list"
            | "view_image" | "web_fetch" | "web_search" | "information_sources" => Some("read"),
            "information_source_record" => Some("write"),
            "apply_patch" => Some("edit"),
            "exec_command" | "write_stdin" | "browser" | "computer_use" => Some("bash"),
            "platform.workspace.write" => Some("write"),
            _ => Self::WORKSPACE_TOOLS.contains(&name).then_some(name),
        }
    }

    pub fn skill_options(kind: Option<AntKind>) -> &'static [&'static str] {
        // Collaboration excludes queens. Independent review is reserved for soldiers.
        const ALL: &[&str] = &[
            "deep_research", "browser_operation", "desktop_operation", "programming",
            "visual_design", "animation", "documents", "data_analysis", "file_management",
            "verification", "collaboration", "review",
        ];
        match kind {
            Some(AntKind::Queen) => &ALL[..ALL.len() - 2],
            Some(AntKind::Soldier) => ALL,
            _ => &ALL[..ALL.len() - 1],
        }
    }

    pub fn allows_tool(&self, kind: Option<AntKind>, permissions: ExecutionPermissions, name: &str) -> bool {
        if (kind == Some(AntKind::Queen) && !AntKind::queen_tool(name))
            || !permissions.allows(name)
        {
            return false;
        }
        Self::workspace_tool(name).is_none_or(|local| {
            permissions.allows(local)
                && self.tools.as_ref().is_none_or(|tools| tools.iter().any(|tool| tool == local))
        })
    }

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
