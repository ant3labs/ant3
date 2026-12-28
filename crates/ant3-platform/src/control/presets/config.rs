use super::*;
use ant3_plugin_api::execution::{Configuration, ModelChoice};
use std::sync::Arc;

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
        let template = self
            .database()
            .active_definition(name, version)?
            .ok_or_else(|| fault(404, "preset_not_found"))?;
        let mut current: Configuration = self
            .database()
            .preset_configuration(&key(name, version))?
            .map(|body| serde_json::from_str(&body))
            .transpose()?
            .unwrap_or_default();
        let execution_changed = patch.execution.is_some();
        if let Some(instructions) = patch.instructions {
            if instructions.trim().is_empty() || instructions.len() > 8192 {
                return Err(fault(400, "invalid_preset_instructions"));
            }
            let definition: Value = serde_json::from_str(&template)?;
            current.instructions =
                (definition["instructions"] != instructions).then_some(instructions);
        }
        if let Some(mut execution) = patch.execution {
            // Local plugin bindings and MCP credentials are never copied from another device.
            if let Some(agent) = &mut execution.agent {
                agent.mcp_servers = current
                    .agent
                    .filter(|old| old.executor == agent.executor)
                    .map(|old| old.mcp_servers)
                    .unwrap_or_default();
            }
            execution.instructions = current.instructions;
            execution.plugins = current.plugins;
            current = execution;
        }
        if let Some(rights) = patch.permissions {
            let kind =
                AntKind::from_preset(name, version).ok_or_else(|| fault(400, "invalid_preset"))?;
            if !rights.is_object() {
                return Err(fault(400, "invalid_settings"));
            }
            let mut changes = json!({"ant_permissions": {}});
            let permission_key = match kind {
                AntKind::Queen => "queen",
                AntKind::Worker => "worker",
                AntKind::Soldier => "soldier",
            };
            changes["ant_permissions"][permission_key] = rights;
            let next = Settings::merged(&self.settings_config()?, &changes)?;
            self.database().save_platform_settings(
                next.core_enabled,
                &next.storage_rows()?,
                now(),
            )?;
        }
        if execution_changed {
            return save_configuration_storage(self, name, version, &template, current);
        }
        // A missing local model must not block an edit to shared instructions.
        let body = serde_json::to_string(&current)?;
        if body.len() > crate::limits::PRESET_WORKER_CONFIG_BYTES {
            return Err(fault(400, "preset_configuration_too_large"));
        }
        self.database()
            .save_preset_runtime_configuration(&key(name, version), &body, now())?;
        Ok(current)
    }

    pub fn configured_preset_provider(
        &self,
        configuration: &Configuration,
        models: &ant3_models::Models,
        preset_name: &str,
        preset_version: &str,
        preset_protocol: &Protocol,
    ) -> PResult<Arc<ant3_models::Provider>> {
        match &configuration.model {
            Some(choice) => self.preset_model(choice),
            None if AntKind::from_preset(preset_name, preset_version).is_some() => models
                .default_provider()
                .ok_or_else(|| fault(400, "model_not_configured")),
            None => Ok(models.get(preset_protocol)?),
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
        let previous = self.preset_configuration(name, version)?;
        let next = save_configuration_storage(self, name, version, &template, configuration)?;
        let previous_value = serde_json::to_value(&previous)?;
        let next_value = serde_json::to_value(&next)?;
        if previous_value != next_value {
            self.record(
                "preset.configuration_changed",
                &format!("{name}@{version}"),
                json!({
                    "changed": crate::runtime_config::changed_keys(&previous_value, &next_value),
                }),
            )?;
        }
        Ok(next)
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

fn key(name: &str, version: &str) -> String {
    format!("preset-configuration:{name}@{version}")
}

fn model_provider(store: &Store, choice: &ModelChoice) -> PResult<Arc<ant3_models::Provider>> {
    let saved = store.database().provider_fields(&choice.service)?;
    model_provider_from_fields(store, choice, saved)
}

fn model_provider_from_fields(
    store: &Store,
    choice: &ModelChoice,
    saved: Option<ant3_storage::repositories::models::ProviderFields>,
) -> PResult<Arc<ant3_models::Provider>> {
    let Some(saved) = saved else {
        let provider = store
            .startup_models
            .get(&choice.service)
            .ok_or_else(|| fault(404, "preset_model_service_not_found"))?;
        if choice.model != provider.model {
            return Err(fault(400, "preset_model_not_available"));
        }
        return Ok(provider.clone());
    };
    if !serde_json::from_str::<Vec<String>>(&saved.models)?.contains(&choice.model) {
        return Err(fault(400, "preset_model_not_available"));
    }
    let options: std::collections::BTreeMap<String, ant3_models::ModelOptions> =
        serde_json::from_str(&saved.options).unwrap_or_default();
    let reasoning: std::collections::BTreeMap<
        String,
        std::collections::BTreeMap<String, String>,
    > = serde_json::from_str(&saved.reasoning).unwrap_or_default();
    let options = crate::storage::model_services::options_for_model(
        &options,
        &reasoning,
        &choice.model,
    );
    let capacity = serde_json::from_str(&saved.capacity)?;
    Ok(Arc::new(crate::storage::model_services::provider_for_model(
        serde_json::from_value(json!(saved.protocol))?,
        &choice.model,
        &saved.base_url,
        &saved.api_key,
        options,
        &capacity,
    )?))
}

pub(super) fn refresh_organization_locks(definition: &mut Value) {
    let refresh = |lock: &mut Value| {
        if lock["kind"] == "organization"
            && let Some(package) = lock["id"].as_str().and_then(crate::organization::package)
            && package["version"] == lock["version"]
        {
            *lock = package;
        }
    };
    if let Some(locks) = definition
        .get_mut("plugin_snapshots")
        .and_then(Value::as_array_mut)
    {
        for lock in locks {
            refresh(lock);
        }
    }
    if let Some(lock) = definition.get_mut("plugin_snapshot") {
        refresh(lock);
    }
}

pub(crate) fn instantiate_configured_storage(
    store: &Store,
    mut definition: Value,
    parameters: &Map<String, Value>,
) -> PResult<Value> {
    refresh_default_role(&mut definition);
    refresh_organization_locks(&mut definition);
    if let (Some(name), Some(version)) =
        (definition["name"].as_str(), definition["version"].as_str())
        && let Some(value) = store.database().preset_configuration(&key(name, version))?
    {
        let configuration: Configuration = serde_json::from_str(&value)?;
        let mut snapshot = definition;
        snapshot["configuration"] = serde_json::to_value(&configuration)?;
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
    configuration: Configuration,
) -> PResult<Configuration> {
    let (configuration, body) =
        prepare_configuration_storage(store, name, version, template, configuration)?;
    store
        .database()
        .save_preset_runtime_configuration(&key(name, version), &body, now())?;
    Ok(configuration)
}

pub(super) fn prepare_configuration_storage(
    store: &Store,
    name: &str,
    version: &str,
    template: &str,
    mut configuration: Configuration,
) -> PResult<(Configuration, String)> {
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
            || groups.iter().collect::<BTreeSet<_>>().len() != groups.len()
            || groups
                .iter()
                .any(|group| !Configuration::TOOL_GROUPS.contains(&group.as_str()))
    }) {
        return Err(fault(400, "invalid_preset_tools"));
    }
    let options = crate::core_host::roles::skill_options(AntKind::from_preset(name, version));
    let custom = store.user_skill_names()?;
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
        model_provider(store, model)?;
    }
    let snapshot = apply_storage(store, serde_json::from_str(template)?, &configuration)?;
    core(&snapshot)?.validate()?;
    parameter_contract(&snapshot)?;
    let body = serde_json::to_string(&configuration)?;
    if body.len() > crate::limits::PRESET_WORKER_CONFIG_BYTES {
        return Err(fault(400, "preset_configuration_too_large"));
    }
    Ok((configuration, body))
}
