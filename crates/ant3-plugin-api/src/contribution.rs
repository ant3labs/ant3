//! Generic declarative plugin contributions.
//!
//! The host validates and registers these descriptors without knowing what
//! business capability a plugin implements. Execution runtimes can be added
//! incrementally without changing the manifest vocabulary.
use crate::identity::valid_name;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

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

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StorageFieldType {
    Text,
    Integer,
    Real,
    Boolean,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StorageDomainField {
    #[serde(rename = "type")]
    pub kind: StorageFieldType,
    #[serde(default)]
    pub required: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_length: Option<u32>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StorageDomainSchema {
    pub fields: BTreeMap<String, StorageDomainField>,
    #[serde(default)]
    pub unique: Vec<Vec<String>>,
}

pub const STORAGE_DOMAIN_MAX_FIELDS: usize = 48;
pub const STORAGE_DOMAIN_MAX_INDEXES: usize = 16;
pub const STORAGE_DOMAIN_MAX_UNIQUE: usize = 8;
pub const STORAGE_DOMAIN_MAX_UNIQUE_FIELDS: usize = 4;
const STORAGE_DOMAIN_FIELD_NAME_BYTES: usize = 48;
const STORAGE_DOMAIN_TEXT_MAX_BYTES: u32 = 65_536;
const STORAGE_DOMAIN_RESERVED_FIELDS: &[&str] = &[
    "id",
    "workshop_id",
    "revision",
    "created_at",
    "updated_at",
    "rowid",
];

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StorageDomainContribution {
    pub name: String,
    pub schema_version: i64,
    pub schema: StorageDomainSchema,
    #[serde(default)]
    pub scope: StorageScope,
    #[serde(default)]
    pub indexes: Vec<String>,
    #[serde(default)]
    pub sync: bool,
}

pub fn validate_storage_domain(domain: &StorageDomainContribution) -> Result<(), String> {
    if !valid_name(&domain.name) || domain.name.len() > 48 {
        return Err("invalid_storage_domain_name".into());
    }
    if domain.schema_version < 1 {
        return Err("invalid_storage_domain_version".into());
    }
    if domain.scope == StorageScope::Workspace {
        return Err("storage_domain_scope_unsupported".into());
    }
    if domain.sync {
        return Err("storage_domain_sync_unsupported".into());
    }
    let fields = &domain.schema.fields;
    if fields.is_empty() || fields.len() > STORAGE_DOMAIN_MAX_FIELDS {
        return Err("storage_domain_field_limit".into());
    }
    for (name, field) in fields {
        if !valid_domain_field_name(name) || STORAGE_DOMAIN_RESERVED_FIELDS.contains(&name.as_str())
        {
            return Err("invalid_storage_domain_field".into());
        }
        match field.kind {
            StorageFieldType::Text => {
                if field
                    .max_length
                    .is_some_and(|limit| limit == 0 || limit > STORAGE_DOMAIN_TEXT_MAX_BYTES)
                {
                    return Err("invalid_storage_domain_field".into());
                }
                if let Some(default) = &field.default {
                    let Some(text) = default.as_str() else {
                        return Err("invalid_storage_domain_default".into());
                    };
                    if text.contains('\0')
                        || field
                            .max_length
                            .is_some_and(|limit| text.len() > limit as usize)
                    {
                        return Err("invalid_storage_domain_default".into());
                    }
                }
            }
            StorageFieldType::Integer | StorageFieldType::Real | StorageFieldType::Boolean => {
                if field.max_length.is_some() {
                    return Err("invalid_storage_domain_field".into());
                }
                if let Some(default) = &field.default {
                    let valid = match field.kind {
                        StorageFieldType::Integer => default.as_i64().is_some(),
                        StorageFieldType::Real => default.as_f64().is_some_and(f64::is_finite),
                        StorageFieldType::Boolean => default.is_boolean(),
                        StorageFieldType::Text => unreachable!(),
                    };
                    if !valid {
                        return Err("invalid_storage_domain_default".into());
                    }
                }
            }
        }
    }
    if domain.indexes.len() > STORAGE_DOMAIN_MAX_INDEXES {
        return Err("storage_domain_index_limit".into());
    }
    let mut indexes = BTreeSet::new();
    for name in &domain.indexes {
        if !fields.contains_key(name) || !indexes.insert(name.as_str()) {
            return Err("invalid_storage_domain_index".into());
        }
    }
    if domain.schema.unique.len() > STORAGE_DOMAIN_MAX_UNIQUE {
        return Err("storage_domain_unique_limit".into());
    }
    let mut unique = BTreeSet::new();
    for columns in &domain.schema.unique {
        if columns.is_empty()
            || columns.len() > STORAGE_DOMAIN_MAX_UNIQUE_FIELDS
            || columns.iter().collect::<BTreeSet<_>>().len() != columns.len()
            || columns.iter().any(|name| !fields.contains_key(name))
            || !unique.insert(columns.clone())
        {
            return Err("invalid_storage_domain_unique".into());
        }
    }
    Ok(())
}

fn valid_domain_field_name(name: &str) -> bool {
    let bytes = name.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= STORAGE_DOMAIN_FIELD_NAME_BYTES
        && bytes[0].is_ascii_lowercase()
        && bytes
            .iter()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || *byte == b'_')
}
