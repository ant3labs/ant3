use serde::{Deserialize, Serialize};
use serde_json::Value;
#[derive(Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum CoverageStatus {
    Open,
    Delegate,
    Supported,
    Limited,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Area {
    pub key: String,
    pub objective: String,
    pub status: CoverageStatus,
    pub evidence: String,
}

#[derive(Deserialize, Serialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum SwarmAction {
    Open {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        portable: Option<bool>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        required_tools: Vec<String>,
        gap_key: String,
        title: String,
        instructions: String,
        acceptance: String,
    },
    OpenBatch {
        tasks: Vec<Value>,
    },
    Offer {
        gap_key: String,
        title: String,
    },
    Recruit {
        gap_key: String,
    },
    Take {
        gap_key: String,
    },
    Release {
        gap_key: String,
    },
    Challenge {
        gap_key: String,
        reason: String,
    },
    Assess {
        areas: Vec<Area>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
    },
    Converge {
        reason: String,
    },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SwarmOpening {
    pub gap_key: String,
    pub title: String,
    pub instructions: String,
    pub acceptance: String,
    #[serde(default)]
    pub portable: bool,
    #[serde(default)]
    pub required_tools: Vec<String>,
}

pub const REQUIRED_TOOLS: &[&str] = &[
    "file.read",
    "file.write",
    "file.edit",
    "file.find",
    "file.grep",
    "workspace.file.list",
    "workspace.file.read",
    "workspace.file.write",
    "workspace.artifact.import",
    "workspace.artifact.publish",
    "workspace.artifact.list",
    "workspace.artifact.read",
    "shell.run",
    "web.read",
    "web.search",
    "source.catalog",
    "knowledge.search",
    "knowledge.read",
    "knowledge.save",
    "memory.search",
    "memory.read",
    "memory.save",
    "history.lookup",
    "browser",
    "computer_use",
    "image.inspect",
    "document.read",
    "document.preview",
    "document.export",
    "data.analyze",
    "media.inspect",
    "media.export",
    "image.create",
];

pub const PORTABLE_TOOLS: &[&str] = &[
    "file.read", "file.write", "file.edit", "file.find", "file.grep",
    "workspace.file.list", "shell.run",
];

fn unique_tools(required: &[String]) -> bool {
    required
        .iter()
        .collect::<std::collections::BTreeSet<_>>()
        .len()
        == required.len()
}

pub fn required_tools_valid(required: &[String]) -> bool {
    unique_tools(required)
        && required
            .iter()
            .all(|name| REQUIRED_TOOLS.contains(&name.as_str()))
}

pub fn portable_tools(required: &[String]) -> bool {
    unique_tools(required)
        && required
            .iter()
            .all(|name| PORTABLE_TOOLS.contains(&name.as_str()))
}
