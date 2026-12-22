use super::*;
use std::sync::Arc;
use ant3_plugin_api::execution::{Configuration, ModelChoice};

/// Settings clients may save the shared instructions, local runtime, or both.
/// Absent sections are preserved, including changes arriving from a peer.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PresetPatch {
    pub instructions: Option<String>,
    pub execution: Option<Configuration>,
    pub permissions: Option<Value>,
}

impl Store {
    pub fn patch_preset(
        &self,
        name: &str,
        version: &str,
        patch: PresetPatch,
    ) -> PResult<Configuration> {
        use crate::settings::Settings;
        self.transaction(|tx| {
            let template = ant3_storage::repositories::presets::active_definition_tx(tx, name, version)?
                .ok_or_else(|| fault(404, "preset_not_found"))?;
            let mut current: Configuration = saved_configuration(tx, name, version)?
                .map(serde_json::from_value).transpose()?.unwrap_or_default();
            let execution_changed = patch.execution.is_some();
            if let Some(instructions) = patch.instructions {
                if instructions.trim().is_empty() || instructions.len() > 8192 {
                    return Err(fault(400, "invalid_preset_instructions"));
                }
                let definition: Value = serde_json::from_str(&template)?;
                current.instructions = (definition["instructions"] != instructions).then_some(instructions);
            }
            if let Some(mut execution) = patch.execution {
                // Local plugin bindings and MCP credentials are never copied from another device.
                if let Some(agent) = &mut execution.agent {
                    agent.mcp_servers = current.agent.filter(|old| old.executor == agent.executor)
                        .map(|old| old.mcp_servers).unwrap_or_default();
                }
                execution.instructions = current.instructions;
                execution.plugins = current.plugins;
                current = execution;
            }
            if let Some(rights) = patch.permissions {
                let kind = AntKind::from_preset(name, version).ok_or_else(|| fault(400, "invalid_preset"))?;
                if !rights.is_object() { return Err(fault(400, "invalid_settings")); }
                let mut changes = json!({"ant_permissions": {}});
                let key = match kind {
                    AntKind::Queen => "queen",
                    AntKind::Worker => "worker",
                    AntKind::Soldier => "soldier",
                };
                changes["ant_permissions"][key] = rights;
                let next = Settings::merged(&Settings::load(tx)?, &changes)?;
                Settings::save(tx, &next)?;
            }
            if execution_changed {
                return save_configuration(self, tx, name, version, &template, current);
            }
            // A missing local model must not block an edit to shared instructions.
            let body = serde_json::to_string(&current)?;
            if body.len() > crate::limits::PRESET_WORKER_CONFIG_BYTES {
                return Err(fault(400, "preset_configuration_too_large"));
            }
            ant3_storage::repositories::presets::upsert_configuration_tx(
                tx, &key(name, version), &body, now(),
            )?;
            Ok(current)
        })
    }

    pub fn configured_preset_provider(
        &self,
        configuration: &Configuration,
        models: &ant3_models::Models,
        preset: &Preset,
    ) -> PResult<Arc<ant3_models::Provider>> {
        match &configuration.model {
            Some(choice) => self.preset_model(choice),
            None if AntKind::from_preset(&preset.name, &preset.version).is_some() =>
                models.default_provider().ok_or_else(|| fault(400,"model_not_configured")),
            None => Ok(models.get(&preset.protocol)?),
        }
    }

    pub fn update_preset_configuration(
        &self,
        name: &str,
        version: &str,
        configuration: Configuration,
    ) -> PResult<Configuration> {
        if !valid_name(name) || !valid_name(version) {
            return Err(fault(400, "invalid_preset"));
        }
        let template = self
            .database()
            .active_definition(name, version)?
            .ok_or_else(|| fault(404, "preset_not_found"))?;
        save_configuration_storage(self, name, version, &template, configuration)
    }

    pub fn preset_configuration(&self, name: &str, version: &str) -> PResult<Configuration> {
        Ok(self
            .database()
            .preset_configuration(&key(name, version))?
            .map(|body| serde_json::from_str(&body))
            .transpose()?
            .unwrap_or_default())
    }

    pub fn preset_model(&self, choice: &ModelChoice) -> PResult<Arc<ant3_models::Provider>> {
        model_provider(self, choice)
    }
}

pub(super) fn save_configuration(
    store: &Store,
    tx: &Transaction<'_>,
    name: &str,
    version: &str,
    template: &str,
    mut configuration: Configuration,
) -> PResult<Configuration> {
    if let Some(skills) = &mut configuration.skills {
        skills.retain(|skill| skill != "writing");
    }
    if configuration.agent_only && configuration.agent.is_none() {
        return Err(fault(400, "invalid_preset_provider_selection"));
    }
    if configuration.agent.as_ref().is_some_and(|agent| {
        !valid_name(&agent.executor)
            || agent.model.as_ref().is_some_and(|model| {
                model.trim().is_empty() || model.len() > crate::limits::PRESET_AGENT_MODEL_BYTES
            })
            || agent.mcp_servers.len() > crate::limits::PRESET_AGENT_MCP_SERVERS
            || agent.mcp_servers.iter().any(|server| {
                !server.is_object() || server["name"].as_str().is_none_or(str::is_empty)
            })
    }) {
        return Err(fault(400, "invalid_preset_agent"));
    }
    if configuration.tool_groups.as_ref().is_some_and(|groups| {
        groups.len() > Configuration::TOOL_GROUPS.len()
            || groups
                .iter()
                .any(|group| !Configuration::TOOL_GROUPS.iter().any(|(id, _)| group == id))
    }) {
        return Err(fault(400, "invalid_preset_tools"));
    }
    if configuration.tools.as_ref().is_some_and(|tools| {
        tools.len() > Configuration::WORKSPACE_TOOLS.len()
            || tools
                .iter()
                .any(|tool| !Configuration::WORKSPACE_TOOLS.contains(&tool.as_str()))
    }) {
        return Err(fault(400, "invalid_preset_tools"));
    }
    let options = ant3_core::roles::skill_options(AntKind::from_preset(name, version));
    let custom = crate::board::management::names_tx(tx)?;
    if configuration.skills.as_ref().is_some_and(|skills| {
        skills.len() > options.len() + custom.len()
            || skills
                .iter()
                .any(|skill| !options.contains(&skill.as_str()) && !custom.contains(skill))
            || skills
                .iter()
                .collect::<std::collections::BTreeSet<_>>()
                .len()
                != skills.len()
    }) {
        return Err(fault(400, "invalid_preset_skills"));
    }
    if let Some(model) = &configuration.model {
        model_provider_in(store, tx, model)?;
    }
    let snapshot = apply(tx, serde_json::from_str(template)?, &configuration)?;
    core(&snapshot)?.validate()?;
    parameter_contract(&snapshot)?;
    let body = serde_json::to_string(&configuration)?;
    if body.len() > crate::limits::PRESET_WORKER_CONFIG_BYTES {
        return Err(fault(400, "preset_configuration_too_large"));
    }
    ant3_storage::repositories::presets::upsert_configuration_tx(
        tx, &key(name, version), &body, now(),
    )?;
    refresh_wandering_models(tx)?;
    Ok(configuration)
}

// Wandering fleets are reusable stock. Preserve locked plugins, parameters and
// the snapshot of every leased instance, including queued and suspended work.
pub(crate) fn refresh_wandering_models(tx: &Transaction<'_>) -> PResult<()> {
    ant3_storage::repositories::presets::refresh_wandering_models_tx(tx)
}

fn key(name: &str, version: &str) -> String {
    format!("preset-configuration:{name}@{version}")
}

fn model_provider_in(
    store: &Store,
    tx: &Transaction<'_>,
    choice: &ModelChoice,
) -> PResult<Arc<ant3_models::Provider>> {
    let saved = ant3_storage::repositories::models::provider_fields_tx(tx, &choice.service)?;
    model_provider_from_fields(store, choice, saved)
}

fn model_provider(
    store: &Store,
    choice: &ModelChoice,
) -> PResult<Arc<ant3_models::Provider>> {
    let saved = store.database().provider_fields(&choice.service)?;
    model_provider_from_fields(store, choice, saved)
}

fn model_provider_from_fields(
    store: &Store,
    choice: &ModelChoice,
    saved: Option<ant3_storage::repositories::models::ProviderFields>,
) -> PResult<Arc<ant3_models::Provider>> {
    let Some((protocol, base, key, models, options)) = saved else {
        let provider = store
            .startup_models
            .get(&choice.service)
            .ok_or_else(|| fault(404, "preset_model_service_not_found"))?;
        if choice.model != provider.model {
            return Err(fault(400, "preset_model_not_available"));
        }
        return Ok(provider.clone());
    };
    if !serde_json::from_str::<Vec<String>>(&models)?.contains(&choice.model) {
        return Err(fault(400, "preset_model_not_available"));
    }
    let options = serde_json::from_str::<
        std::collections::BTreeMap<String, ant3_models::ModelOptions>,
    >(&options)
    .unwrap_or_default()
    .remove(&choice.model)
    .unwrap_or_default();
    Ok(Arc::new(ant3_models::Provider::new_with_options(
        serde_json::from_value(json!(protocol))?,
        choice.model.clone(),
        base,
        key,
        options,
    )?))
}

pub(crate) fn saved_configuration(
    tx: &Transaction<'_>,
    name: &str,
    version: &str,
) -> PResult<Option<Value>> {
    ant3_storage::repositories::presets::saved_configuration_tx(tx, &key(name, version))?
    .map(|body| serde_json::from_str(&body).map_err(Into::into))
    .transpose()
}

fn apply(
    tx: &Transaction<'_>,
    mut snapshot: Value,
    configuration: &Configuration,
) -> PResult<Value> {
    if let Some(instructions) = &configuration.instructions {
        snapshot["instructions"] = json!(instructions);
    }
    if let Some(plugins) = &configuration.plugins {
        let mut ids = BTreeSet::new();
        if plugins.len() > crate::limits::PRESET_PLUGIN_COUNT
            || plugins.iter().any(|plugin| !ids.insert(&plugin.id))
        {
            return Err(fault(400, "invalid_preset_plugin_bindings"));
        }
        let locks = plugins
            .iter()
            .map(|plugin| lock_plugin(tx, plugin))
            .collect::<PResult<Vec<_>>>()?;
        snapshot["plugin_snapshots"] = json!(locks);
    }
    Ok(snapshot)
}

pub(crate) fn instantiate_configured(
    tx: &Transaction<'_>,
    mut definition: Value,
    parameters: &Map<String, Value>,
) -> PResult<Value> {
    refresh_default_role(&mut definition);
    if let (Some(name), Some(version)) =
        (definition["name"].as_str(), definition["version"].as_str())
        && let Some(value) = saved_configuration(tx, name, version)?
    {
        definition = apply(tx, definition, &serde_json::from_value(value.clone())?)?;
        definition["configuration"] = value;
    }
    instantiate(definition, parameters)
}

pub(crate) fn instantiate_configured_storage(
    store: &Store,
    mut definition: Value,
    parameters: &Map<String, Value>,
) -> PResult<Value> {
    refresh_default_role(&mut definition);
    if let (Some(name), Some(version)) =
        (definition["name"].as_str(), definition["version"].as_str())
        && let Some(value) = store.database().preset_configuration(&key(name, version))?
    {
        let configuration: Configuration = serde_json::from_str(&value)?;
        let mut snapshot = definition;
        if let Some(instructions) = &configuration.instructions {
            snapshot["instructions"] = json!(instructions);
        }
        if let Some(plugins) = &configuration.plugins {
            let mut ids = BTreeSet::new();
            if plugins.len() > crate::limits::PRESET_PLUGIN_COUNT
                || plugins.iter().any(|plugin| !ids.insert(&plugin.id))
            {
                return Err(fault(400, "invalid_preset_plugin_bindings"));
            }
            let locks = plugins
                .iter()
                .map(|plugin| super::lock_plugin_storage(store, plugin))
                .collect::<PResult<Vec<_>>>()?;
            snapshot["plugin_snapshots"] = json!(locks);
        }
        definition = snapshot;
    }
    instantiate(definition, parameters)
}

fn apply_storage(
    store: &Store,
    mut snapshot: Value,
    configuration: &Configuration,
) -> PResult<Value> {
    if let Some(instructions) = &configuration.instructions {
        snapshot["instructions"] = json!(instructions);
    }
    if let Some(plugins) = &configuration.plugins {
        let mut ids = std::collections::BTreeSet::new();
        if plugins.len() > crate::limits::PRESET_PLUGIN_COUNT
            || plugins.iter().any(|plugin| !ids.insert(&plugin.id))
        {
            return Err(fault(400, "invalid_preset_plugin_bindings"));
        }
        let locks = plugins
            .iter()
            .map(|plugin| super::lock_plugin_storage(store, plugin))
            .collect::<PResult<Vec<_>>>()?;
        snapshot["plugin_snapshots"] = json!(locks);
    }
    Ok(snapshot)
}

pub(super) fn save_configuration_storage(
    store: &Store,
    name: &str,
    version: &str,
    template: &str,
    mut configuration: Configuration,
) -> PResult<Configuration> {
    if let Some(skills) = &mut configuration.skills {
        skills.retain(|skill| skill != "writing");
    }
    if configuration.agent_only && configuration.agent.is_none() {
        return Err(fault(400, "invalid_preset_provider_selection"));
    }
    if configuration.agent.as_ref().is_some_and(|agent| {
        !valid_name(&agent.executor)
            || agent.model.as_ref().is_some_and(|model| {
                model.trim().is_empty() || model.len() > crate::limits::PRESET_AGENT_MODEL_BYTES
            })
            || agent.mcp_servers.len() > crate::limits::PRESET_AGENT_MCP_SERVERS
            || agent.mcp_servers.iter().any(|server| {
                !server.is_object() || server["name"].as_str().is_none_or(str::is_empty)
            })
    }) {
        return Err(fault(400, "invalid_preset_agent"));
    }
    if configuration.tool_groups.as_ref().is_some_and(|groups| {
        groups.len() > Configuration::TOOL_GROUPS.len()
            || groups
                .iter()
                .any(|group| !Configuration::TOOL_GROUPS.iter().any(|(id, _)| group == id))
    }) {
        return Err(fault(400, "invalid_preset_tools"));
    }
    if configuration.tools.as_ref().is_some_and(|tools| {
        tools.len() > Configuration::WORKSPACE_TOOLS.len()
            || tools
                .iter()
                .any(|tool| !Configuration::WORKSPACE_TOOLS.contains(&tool.as_str()))
    }) {
        return Err(fault(400, "invalid_preset_tools"));
    }
    let options = ant3_core::roles::skill_options(AntKind::from_preset(name, version));
    let custom = store.user_skill_names()?;
    if configuration.skills.as_ref().is_some_and(|skills| {
        skills.len() > options.len() + custom.len()
            || skills
                .iter()
                .any(|skill| !options.contains(&skill.as_str()) && !custom.contains(skill))
            || skills.iter().collect::<std::collections::BTreeSet<_>>().len() != skills.len()
    }) {
        return Err(fault(400, "invalid_preset_skills"));
    }
    if let Some(model) = &configuration.model {
        model_provider(store, model)?;
    }
    let snapshot = apply_storage(store, serde_json::from_str(template)?, &configuration)?;
    core(&snapshot)?.validate()?;
    parameter_contract(&snapshot)?;
    let body = serde_json::to_string(&configuration)?;
    if body.len() > crate::limits::PRESET_WORKER_CONFIG_BYTES {
        return Err(fault(400, "preset_configuration_too_large"));
    }
    store
        .database()
        .save_preset_runtime_configuration(&key(name, version), &body, now())?;
    Ok(configuration)
}
