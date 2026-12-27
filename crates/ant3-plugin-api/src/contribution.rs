//! Generic declarative plugin contributions.
//!
//! The host validates and registers these descriptors without knowing what
//! business capability a plugin implements. Execution runtimes can be added
//! incrementally without changing the manifest vocabulary.
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const UI_SLOTS: &[&str] = &[
    "sidebar.item",
    "settings.section",
    "workspace.panel",
    "task.detail.tab",
    "tool.renderer",
    "message.action",
    "composer.action",
];

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Contributions {
    pub actions: Vec<ActionContribution>,
    pub tools: Vec<ToolContribution>,
    pub settings: Vec<SettingsContribution>,
    pub jobs: Vec<JobContribution>,
    pub events: Vec<EventContribution>,
    #[serde(alias = "ui.slots")]
    pub ui_slots: Vec<UiSlotContribution>,
    pub routes: Vec<RouteContribution>,
    pub lifecycle: Option<LifecycleContribution>,
    #[serde(alias = "storage.domains")]
    pub storage_domains: Vec<StorageDomainContribution>,
}

impl Contributions {
    pub fn is_empty(&self) -> bool {
        self.actions.is_empty()
            && self.tools.is_empty()
            && self.settings.is_empty()
            && self.jobs.is_empty()
            && self.events.is_empty()
            && self.ui_slots.is_empty()
            && self.routes.is_empty()
            && self.lifecycle.is_none()
            && self.storage_domains.is_empty()
    }

    pub fn kinds(&self) -> Vec<&'static str> {
        let mut kinds = Vec::new();
        if !self.actions.is_empty() {
            kinds.push("actions");
        }
        if !self.tools.is_empty() {
            kinds.push("tools");
        }
        if !self.settings.is_empty() {
            kinds.push("settings");
        }
        if !self.jobs.is_empty() {
            kinds.push("jobs");
        }
        if !self.events.is_empty() {
            kinds.push("events");
        }
        if !self.ui_slots.is_empty() {
            kinds.push("ui.slots");
        }
        if !self.routes.is_empty() {
            kinds.push("routes");
        }
        if self.lifecycle.is_some() {
            kinds.push("lifecycle");
        }
        if !self.storage_domains.is_empty() {
            kinds.push("storage.domains");
        }
        kinds
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ActionContribution {
    pub id: String,
    pub description: String,
    pub permissions: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ToolContribution {
    pub name: String,
    pub description: String,
    #[serde(alias = "inputSchema")]
    pub input_schema: Value,
    pub permissions: Vec<String>,
    pub mutates: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SettingsScope {
    #[default]
    Device,
    Workshop,
    Workspace,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SettingsFieldKind {
    #[default]
    Text,
    Secret,
    Boolean,
    Number,
    Select,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SettingsField {
    pub key: String,
    #[serde(rename = "type")]
    pub kind: SettingsFieldKind,
    pub title: String,
    pub description: String,
    pub required: bool,
    pub default: Option<Value>,
    pub options: Vec<String>,
    pub minimum: Option<f64>,
    pub maximum: Option<f64>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SettingsContribution {
    pub id: String,
    pub title: String,
    pub description: String,
    pub scope: SettingsScope,
    pub fields: Vec<SettingsField>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum JobTrigger {
    Interval { every_ms: i64 },
    Calendar { expression: String },
    File { path: Option<String> },
    Event { on: Vec<String> },
    Daemon,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JobContribution {
    pub id: String,
    #[serde(default)]
    pub description: String,
    pub action: String,
    pub trigger: JobTrigger,
    #[serde(default)]
    pub permissions: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct EventContribution {
    pub id: String,
    pub on: Vec<String>,
    pub action: String,
    pub permissions: Vec<String>,
    pub filter: Option<Value>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UiSlotContribution {
    pub slot: String,
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub icon: Option<String>,
    #[serde(default)]
    pub page: Option<String>,
    #[serde(default)]
    pub order: i32,
    #[serde(default)]
    pub platforms: Vec<String>,
    #[serde(default)]
    pub permissions: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RouteContribution {
    pub id: String,
    pub method: String,
    pub path: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub permissions: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct LifecycleContribution {
    pub on_install: Option<String>,
    pub on_enable: Option<String>,
    pub on_disable: Option<String>,
    pub on_upgrade: Option<String>,
    pub on_uninstall: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StorageScope {
    #[default]
    Device,
    Workshop,
    Workspace,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StorageDomainContribution {
    pub name: String,
    pub schema_version: i64,
    pub schema: Value,
    #[serde(default)]
    pub scope: StorageScope,
    #[serde(default)]
    pub indexes: Vec<String>,
    #[serde(default)]
    pub sync: bool,
}
