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

    fn group<'a>(name: &'a str, category: &'a str) -> &'a str {
        match name {
            "web.read" | "web.search" | "source.catalog" => "web",
            "browser" | "computer_use" => name,
            "image.create" => "image_create",
            "image.inspect" | "document.preview" => "visual",
            "document.read" => "documents_read",
            "document.export" | "media.export" => "export",
            "data.analyze" => "analysis",
            "media.inspect" => "media",
            _ => category,
        }
    }

    /// Group IDs are settings categories; callers use canonical tool names.
    pub fn tool_group(name: &str) -> Option<&str> {
        Self::workspace_category(name).map(|category| Self::group(name, category))
    }

    /// Base category used by both Preset groups and permission ceilings.
    pub(crate) fn workspace_category(name: &str) -> Option<&'static str> {
        match name {
            "schedule.list" | "skill.list" => Some("read"),
            "schedule.change" | "skill.save" => Some("write"),
            "file.read"
            | "workspace.file.read"
            | "file.find"
            | "file.grep"
            | "workspace.file.list"
            | "workspace.artifact.list"
            | "workspace.artifact.read"
            | "knowledge.search"
            | "history.lookup"
            | "image.inspect"
            | "document.preview"
            | "document.read"
            | "data.analyze"
            | "media.inspect"
            | "web.read"
            | "web.search"
            | "source.catalog" => Some("read"),
            "file.write"
            | "workspace.file.write"
            | "workspace.artifact.import"
            | "workspace.artifact.publish"
            | "workspace.temporary.publish"
            | "media.export"
            | "image.create"
            | "document.export"
            => Some("write"),
            "file.edit" | "file.patch" => Some("edit"),
            "shell.run" | "shell.start" | "shell.session" | "browser" | "computer_use" => {
                Some("bash")
            }
            _ => None,
        }
    }

    pub fn allows_tool(&self, queen: bool, permissions: ExecutionPermissions, name: &str) -> bool {
        let category = Self::workspace_category(name);
        if (queen
            && !crate::permissions::queen_tool(
                name,
                category.is_some()
                    && !matches!(name, "workspace.artifact.list" | "workspace.artifact.read"),
            ))
            || !permissions.allows(name)
            || Self::automation_skill(name).is_some_and(|skill| {
                self.skills
                    .as_ref()
                    .is_some_and(|enabled| !enabled.iter().any(|item| item == skill))
            })
        {
            return false;
        }
        category.is_none_or(|category| match &self.tool_groups {
            Some(groups) => groups
                .iter()
                .any(|tool| tool == Self::group(name, category)),
            None => self
                .tools
                .as_ref()
                .is_none_or(|tools| tools.iter().any(|tool| tool == category)),
        })
    }

    fn automation_skill(name: &str) -> Option<&'static str> {
        match name {
            "schedule.list" | "schedule.change" => Some("task_scheduling"),
            "skill.list" | "skill.save" => Some("skill_creator"),
            _ => None,
        }
    }

    pub fn allows_required_tools(
        &self,
        queen: bool,
        permissions: ExecutionPermissions,
        required: &[String],
        available: &[crate::tool::ToolSpec],
    ) -> bool {
        required.is_empty()
            || (!self.agent_only
                && required.iter().all(|name| {
                    available.iter().any(|tool| tool.name == *name)
                        && self.allows_tool(queen, permissions, name)
                }))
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
