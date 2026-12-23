//! Execution-side configuration selected by a control-plane preset.

use crate::{
    error::{PResult, fault},
    identity::valid_name,
    permissions::ExecutionPermissions,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PluginRef {
    pub id: String,
    pub version: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Configuration {
    pub instructions: Option<String>,
    pub model: Option<ModelChoice>,
    pub agent: Option<AgentChoice>,
    pub agent_only: bool,
    pub tools: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_groups: Option<Vec<String>>,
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
    pub const TOOL_GROUPS: &'static [(&'static str, &'static str)] = &[
        ("read", "read"),
        ("write", "write"),
        ("edit", "edit"),
        ("bash", "bash"),
        ("web", "read"),
        ("browser", "bash"),
        ("computer_use", "bash"),
        ("visual", "read"),
        ("documents_read", "read"),
        ("export", "write"),
        ("analysis", "read"),
        ("media", "read"),
        ("image_create", "write"),
    ];

    fn group<'a>(name: &'a str, legacy: &'a str) -> &'a str {
        match name {
            "web_fetch" | "web_search" | "information_sources" => "web",
            "browser" | "computer_use" | "image_create" => name,
            "visual_inspect" | "render_preview" => "visual",
            "document_read" => "documents_read",
            "document_export" | "media_export" => "export",
            "data_analysis" => "analysis",
            "media_inspect" => "media",
            _ => legacy,
        }
    }

    fn workspace_tool(name: &str) -> Option<&str> {
        match name {
            "platform.schedule.list" | "platform.skill.list" => Some("read"),
            "platform.schedule.change" | "platform.skill.save" => Some("write"),
            "platform.workspace.read"
            | "find"
            | "grep"
            | "platform.workspace.list"
            | "visual_inspect"
            | "render_preview"
            | "document_read"
            | "data_analysis"
            | "media_inspect"
            | "web_fetch"
            | "web_search"
            | "information_sources" => Some("read"),
            "media_export" | "image_create" | "document_export" | "information_source_record" => {
                Some("write")
            }
            "apply_patch" => Some("edit"),
            "exec_command" | "write_stdin" | "browser" | "computer_use" => Some("bash"),
            "platform.workspace.write" => Some("write"),
            _ => Self::WORKSPACE_TOOLS.contains(&name).then_some(name),
        }
    }

    pub fn allows_tool(&self, queen: bool, permissions: ExecutionPermissions, name: &str) -> bool {
        if (queen && !crate::permissions::queen_tool(name, Self::workspace_tool(name).is_some()))
            || !permissions.allows(name)
        {
            return false;
        }
        Self::workspace_tool(name).is_none_or(|local| {
            permissions.allows(local)
                && match &self.tool_groups {
                    Some(groups) => groups.iter().any(|tool| tool == Self::group(name, local)),
                    None => self
                        .tools
                        .as_ref()
                        .is_none_or(|tools| tools.iter().any(|tool| tool == local)),
                }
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

    pub fn validate_plugin_reference(reference: &PluginRef) -> PResult<()> {
        if valid_name(&reference.id) && valid_name(&reference.version) {
            Ok(())
        } else {
            Err(fault(400, "invalid_plugin_reference"))
        }
    }
}

/// Read legacy and current ordered plugin bindings from a preset snapshot.
pub fn bindings(snapshot: &Value) -> Vec<Value> {
    snapshot
        .get("plugin_snapshots")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_else(|| {
            snapshot
                .get("plugin_snapshot")
                .cloned()
                .into_iter()
                .collect()
        })
        .into_iter()
        .filter(|plugin| {
            !(plugin["kind"] == "organization"
                && matches!(
                    plugin["id"].as_str(),
                    Some("text" | "web.fetch" | "web.search")
                ))
        })
        .collect()
}
