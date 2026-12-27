//! Generic manifest contribution registry.
//!
//! Registration understands only generic contribution shapes. It never maps a
//! plugin id to a business capability.
use crate::trigger::CronSchedule;
use ant3_plugin_api::contribution::{
    ActionContribution, Contributions, JobTrigger, SettingsContribution, SettingsField,
    SettingsFieldKind, SettingsScope, StorageDomainContribution, UI_SLOTS,
};
use ant3_plugin_api::{API_VERSION, PluginManifest, identity::valid_name};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

const PACKAGE_API: &str = "ant3.plugin/1";
const MAX_FIELDS: usize = 128;
const MAX_CONTRIBUTIONS: usize = 256;

pub fn runtime_supported(kind: &str) -> bool {
    matches!(kind, "tools" | "settings" | "actions" | "jobs" | "events")
}

#[derive(Clone, Debug, Default)]
pub struct ContributionRegistry {
    manifests: Vec<PluginManifest>,
    by_id: BTreeMap<String, usize>,
    action_owners: BTreeMap<String, String>,
    tool_owners: BTreeMap<String, String>,
    ui_slots: BTreeSet<(String, String)>,
    routes: BTreeSet<(String, String)>,
}

impl ContributionRegistry {
    pub fn register(&mut self, manifest: PluginManifest) -> Result<(), String> {
        validate_manifest(&manifest)?;
        if self.by_id.contains_key(&manifest.id) {
            return Err("duplicate_plugin_id".into());
        }
        if let Some(group) = manifest.exclusive_group.as_deref() {
            let conflicts = self.manifests.iter().any(|existing| {
                existing.exclusive_group.as_deref() == Some(group)
                    && existing.default_enabled
                    && manifest.default_enabled
            });
            if conflicts {
                return Err("exclusive_group_default_conflict".into());
            }
        }
        let mut new_tools = BTreeSet::new();
        let mut new_actions = BTreeSet::new();
        let mut new_slots = BTreeSet::new();
        let mut new_routes = BTreeSet::new();
        for action in &manifest.contributions.actions {
            if !new_actions.insert(action.id.clone()) || self.action_owners.contains_key(&action.id)
            {
                return Err("duplicate_action_contribution".into());
            }
        }
        for tool in &manifest.contributions.tools {
            if !valid_name(&tool.name) {
                return Err("invalid_contribution_tool_name".into());
            }
            if !new_tools.insert(tool.name.clone()) || self.tool_owners.contains_key(&tool.name) {
                return Err("duplicate_tool_contribution".into());
            }
        }
        for slot in &manifest.contributions.ui_slots {
            let key = (slot.slot.clone(), slot.id.clone());
            if !new_slots.insert(key.clone()) || self.ui_slots.contains(&key) {
                return Err("duplicate_ui_slot_contribution".into());
            }
        }
        for route in &manifest.contributions.routes {
            let key = (route.method.clone(), route.path.clone());
            if !new_routes.insert(key.clone()) || self.routes.contains(&key) {
                return Err("duplicate_route_contribution".into());
            }
        }
        let index = self.manifests.len();
        self.by_id.insert(manifest.id.clone(), index);
        for action in &manifest.contributions.actions {
            self.action_owners
                .insert(action.id.clone(), manifest.id.clone());
        }
        for tool in &manifest.contributions.tools {
            self.tool_owners
                .insert(tool.name.clone(), manifest.id.clone());
        }
        self.ui_slots.extend(new_slots);
        self.routes.extend(new_routes);
        self.manifests.push(manifest);
        Ok(())
    }

    pub fn manifests(&self) -> &[PluginManifest] {
        &self.manifests
    }

    pub fn manifest(&self, id: &str) -> Option<&PluginManifest> {
        self.by_id
            .get(id)
            .and_then(|index| self.manifests.get(*index))
    }

    pub fn settings_section(
        &self,
        plugin_id: &str,
        section_id: &str,
    ) -> Option<&SettingsContribution> {
        self.manifest(plugin_id)?
            .contributions
            .settings
            .iter()
            .find(|section| section.id == section_id)
    }

    pub fn tool_owner(&self, name: &str) -> Option<&str> {
        self.tool_owners.get(name).map(String::as_str)
    }

    pub fn action_owner(&self, action_id: &str) -> Option<&str> {
        self.action_owners.get(action_id).map(String::as_str)
    }

    pub fn action_contribution(
        &self,
        plugin_id: &str,
        action_id: &str,
    ) -> Option<&ActionContribution> {
        self.manifest(plugin_id)?
            .contributions
            .actions
            .iter()
            .find(|action| action.id == action_id)
    }

    pub fn contribution_count(&self) -> usize {
        self.manifests
            .iter()
            .map(|manifest| {
                let contributions = &manifest.contributions;
                contributions.actions.len()
                    + contributions.tools.len()
                    + contributions.settings.len()
                    + contributions.jobs.len()
                    + contributions.events.len()
                    + contributions.ui_slots.len()
                    + contributions.routes.len()
                    + usize::from(contributions.lifecycle.is_some())
                    + contributions.storage_domains.len()
            })
            .sum()
    }
}

fn validate_manifest(manifest: &PluginManifest) -> Result<(), String> {
    if !valid_name(&manifest.id) {
        return Err("invalid_plugin_id".into());
    }
    if manifest.version.trim().is_empty() || manifest.version.len() > 64 {
        return Err("invalid_plugin_version".into());
    }
    if manifest.api_version != API_VERSION && manifest.api_version != PACKAGE_API {
        return Err("plugin_api_version_unsupported".into());
    }
    if manifest.title.trim().is_empty() || manifest.title.len() > 120 {
        return Err("invalid_plugin_title".into());
    }
    if manifest.description.len() > 4096 {
        return Err("invalid_plugin_description".into());
    }
    if manifest.category.trim().is_empty() || manifest.category.len() > 64 {
        return Err("invalid_plugin_category".into());
    }
    if manifest
        .exclusive_group
        .as_deref()
        .is_some_and(|group| !valid_name(group))
    {
        return Err("invalid_exclusive_group".into());
    }
    if manifest
        .requires
        .iter()
        .any(|required| !valid_name(required))
    {
        return Err("invalid_plugin_requirement".into());
    }
    if manifest
        .permissions
        .iter()
        .any(|permission| !valid_name(permission))
    {
        return Err("invalid_plugin_permission".into());
    }
    validate_contributions(&manifest.contributions)?;
    let declared = manifest
        .permissions
        .iter()
        .map(String::as_str)
        .collect::<BTreeSet<_>>();
    let contributions = &manifest.contributions;
    let referenced = contributions
        .actions
        .iter()
        .flat_map(|item| item.permissions.iter())
        .chain(
            contributions
                .tools
                .iter()
                .flat_map(|item| item.permissions.iter()),
        )
        .chain(
            contributions
                .jobs
                .iter()
                .flat_map(|item| item.permissions.iter()),
        )
        .chain(
            contributions
                .events
                .iter()
                .flat_map(|item| item.permissions.iter()),
        )
        .chain(
            contributions
                .ui_slots
                .iter()
                .flat_map(|item| item.permissions.iter()),
        )
        .chain(
            contributions
                .routes
                .iter()
                .flat_map(|item| item.permissions.iter()),
        );
    if referenced
        .into_iter()
        .any(|permission| !declared.contains(permission.as_str()))
    {
        return Err("undeclared_contribution_permission".into());
    }
    Ok(())
}

fn validate_contributions(contributions: &Contributions) -> Result<(), String> {
    let total = contributions.actions.len()
        + contributions.tools.len()
        + contributions.settings.len()
        + contributions.jobs.len()
        + contributions.events.len()
        + contributions.ui_slots.len()
        + contributions.routes.len()
        + usize::from(contributions.lifecycle.is_some())
        + contributions.storage_domains.len();
    if total > MAX_CONTRIBUTIONS {
        return Err("too_many_contributions".into());
    }
    let mut action_ids = BTreeSet::new();
    for action in &contributions.actions {
        if !valid_name(&action.id) || !action_ids.insert(action.id.clone()) {
            return Err("invalid_action_contribution".into());
        }
        if action
            .permissions
            .iter()
            .any(|permission| !valid_name(permission))
        {
            return Err("invalid_contribution_permission".into());
        }
    }
    for tool in &contributions.tools {
        if !valid_name(&tool.name) {
            return Err("invalid_contribution_tool_name".into());
        }
        if !tool.input_schema.is_null() && !tool.input_schema.is_object() {
            return Err("invalid_tool_input_schema".into());
        }
        if tool
            .permissions
            .iter()
            .any(|permission| !valid_name(permission))
        {
            return Err("invalid_contribution_permission".into());
        }
    }
    let mut section_ids = BTreeSet::new();
    for section in &contributions.settings {
        validate_settings_section(section, &mut section_ids)?;
    }
    let mut job_ids = BTreeSet::new();
    for job in &contributions.jobs {
        if !valid_name(&job.id)
            || !job_ids.insert(job.id.clone())
            || !action_ids.contains(&job.action)
        {
            return Err("invalid_job_contribution".into());
        }
        match &job.trigger {
            JobTrigger::Interval { every_ms } if !(250..=31_622_400_000).contains(every_ms) => {
                return Err("invalid_job_trigger".into());
            }
            JobTrigger::Calendar { expression } => {
                CronSchedule::parse(expression).map_err(|_| "invalid_job_trigger".to_owned())?;
            }
            JobTrigger::File { path } => {
                if path.as_deref().is_none_or(|path| path.trim().is_empty()) {
                    return Err("invalid_job_trigger".into());
                }
            }
            JobTrigger::Event { on } if on.is_empty() => {
                return Err("invalid_job_trigger".into());
            }
            JobTrigger::Event { on } if on.iter().any(|name| name != "*" && !valid_name(name)) => {
                return Err("invalid_job_trigger".into());
            }
            _ => {}
        }
        if job
            .permissions
            .iter()
            .any(|permission| !valid_name(permission))
        {
            return Err("invalid_contribution_permission".into());
        }
    }
    let mut event_ids = BTreeSet::new();
    for event in &contributions.events {
        if !valid_name(&event.id)
            || !event_ids.insert(event.id.clone())
            || !action_ids.contains(&event.action)
            || event.on.is_empty()
            || event.on.iter().any(|name| name != "*" && !valid_name(name))
        {
            return Err("invalid_event_contribution".into());
        }
        if event
            .filter
            .as_ref()
            .is_some_and(|filter| !filter.is_object())
        {
            return Err("invalid_event_filter".into());
        }
        if event
            .permissions
            .iter()
            .any(|permission| !valid_name(permission))
        {
            return Err("invalid_contribution_permission".into());
        }
    }
    let mut slot_ids = BTreeSet::new();
    for slot in &contributions.ui_slots {
        if !UI_SLOTS.contains(&slot.slot.as_str())
            || !valid_name(&slot.id)
            || !slot_ids.insert((slot.slot.clone(), slot.id.clone()))
            || slot.title.trim().is_empty()
        {
            return Err("invalid_ui_slot_contribution".into());
        }
        if slot
            .permissions
            .iter()
            .any(|permission| !valid_name(permission))
        {
            return Err("invalid_contribution_permission".into());
        }
    }
    for route in &contributions.routes {
        let method = route.method.to_ascii_uppercase();
        if !valid_name(&route.id)
            || !matches!(method.as_str(), "GET" | "POST" | "PUT" | "PATCH" | "DELETE")
            || !route.path.starts_with('/')
            || route.path.contains(char::is_whitespace)
            || route.path.contains('#')
        {
            return Err("invalid_route_contribution".into());
        }
        if route
            .permissions
            .iter()
            .any(|permission| !valid_name(permission))
        {
            return Err("invalid_contribution_permission".into());
        }
    }
    if let Some(lifecycle) = &contributions.lifecycle {
        for hook in [
            &lifecycle.on_install,
            &lifecycle.on_enable,
            &lifecycle.on_disable,
            &lifecycle.on_upgrade,
            &lifecycle.on_uninstall,
        ]
        .into_iter()
        .flatten()
        {
            if !valid_name(hook) {
                return Err("invalid_lifecycle_contribution".into());
            }
        }
    }
    let mut domains = BTreeSet::new();
    for domain in &contributions.storage_domains {
        validate_storage_domain(domain, &mut domains)?;
    }
    Ok(())
}

fn validate_settings_section(
    section: &SettingsContribution,
    seen_sections: &mut BTreeSet<String>,
) -> Result<(), String> {
    if !valid_name(&section.id)
        || !seen_sections.insert(section.id.clone())
        || section.title.trim().is_empty()
        || section.fields.is_empty()
        || section.fields.len() > MAX_FIELDS
    {
        return Err("invalid_settings_contribution".into());
    }
    if section.scope != SettingsScope::Device {
        // Non-device scopes are reserved in the manifest vocabulary but the
        // storage runtime only supports device scope in this phase.
        return Err("settings_scope_unsupported".into());
    }
    let mut keys = BTreeSet::new();
    for field in &section.fields {
        validate_settings_field(field, &mut keys)?;
    }
    Ok(())
}

fn validate_settings_field(
    field: &SettingsField,
    seen_keys: &mut BTreeSet<String>,
) -> Result<(), String> {
    let valid_key = !field.key.is_empty()
        && field.key.len() <= 64
        && field.key.as_bytes()[0].is_ascii_lowercase()
        && field
            .key
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_');
    if !valid_key || !seen_keys.insert(field.key.clone()) || field.title.trim().is_empty() {
        return Err("invalid_settings_field".into());
    }
    if let Some(default) = &field.default {
        validate_setting_value(field, default)?;
    }
    match field.kind {
        SettingsFieldKind::Select => {
            if field.options.is_empty()
                || field
                    .options
                    .iter()
                    .any(|option| option.is_empty() || option.chars().any(char::is_control))
            {
                return Err("invalid_settings_select".into());
            }
            if let Some(default) = field.default.as_ref().and_then(Value::as_str)
                && !field.options.iter().any(|option| option == default)
            {
                return Err("invalid_settings_default".into());
            }
        }
        SettingsFieldKind::Number => {
            if let (Some(min), Some(max)) = (field.minimum, field.maximum)
                && min > max
            {
                return Err("invalid_settings_range".into());
            }
        }
        _ => {}
    }
    Ok(())
}

pub fn validate_setting_value(field: &SettingsField, value: &Value) -> Result<(), String> {
    match field.kind {
        SettingsFieldKind::Text | SettingsFieldKind::Secret => {
            let text = value.as_str().ok_or("invalid_settings_value")?;
            if text.len() > 65_536 || text.contains('\0') {
                return Err("invalid_settings_value".into());
            }
        }
        SettingsFieldKind::Boolean => {
            if !value.is_boolean() {
                return Err("invalid_settings_value".into());
            }
        }
        SettingsFieldKind::Number => {
            let number = value.as_f64().ok_or("invalid_settings_value")?;
            if !number.is_finite()
                || field.minimum.is_some_and(|min| number < min)
                || field.maximum.is_some_and(|max| number > max)
            {
                return Err("invalid_settings_value".into());
            }
        }
        SettingsFieldKind::Select => {
            let selected = value.as_str().ok_or("invalid_settings_value")?;
            if !field.options.iter().any(|option| option == selected) {
                return Err("invalid_settings_value".into());
            }
        }
    }
    Ok(())
}

fn validate_storage_domain(
    domain: &StorageDomainContribution,
    seen: &mut BTreeSet<String>,
) -> Result<(), String> {
    if !valid_name(&domain.name)
        || domain.schema_version < 1
        || !domain.schema.is_object()
        || !seen.insert(domain.name.clone())
        || domain.indexes.len() > 64
        || domain.indexes.iter().any(|index| !valid_name(index))
    {
        return Err("invalid_storage_domain_contribution".into());
    }
    Ok(())
}
