use serde::{Deserialize, Serialize};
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
    },
    Converge {
        reason: String,
    },
}

pub const REQUIRED_TOOLS: &[&str] = &[
    "read",
    "write",
    "edit",
    "bash",
    "web_fetch",
    "web_search",
    "browser",
    "computer_use",
    "visual_inspect",
    "document_read",
    "document_export",
    "data_analysis",
    "media_inspect",
    "media_export",
    "image_create",
];

pub fn portable_tools(required: &[String]) -> bool {
    required
        .iter()
        .all(|name| matches!(name.as_str(), "read" | "write" | "edit" | "bash"))
        && required
            .iter()
            .collect::<std::collections::BTreeSet<_>>()
            .len()
            == required.len()
}
