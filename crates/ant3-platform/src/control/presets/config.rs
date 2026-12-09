use super::*;
use serde::Serialize;
use std::sync::Arc;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Configuration {
    pub instructions: Option<String>,
    pub model: Option<ModelChoice>,
    pub agent: Option<AgentChoice>,
    // Stored as agent_only for compatibility with existing clients and snapshots.
    pub agent_only: bool,
    pub tools: Option<Vec<String>>,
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
    pub fn use_external_agent(&self, harness_available: bool, agent_available: bool) -> bool {
        agent_available && (self.agent_only || !harness_available)
    }

    pub fn model_provider(
        &self,
        store: &Store,
        models: &ant3_models::Models,
        preset: &Preset,
    ) -> PResult<Arc<ant3_models::Provider>> {
        match &self.model {
            Some(choice) => Ok(Arc::new(store.preset_model(choice)?)),
            None => Ok(models.worker_provider(preset)?),
        }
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

impl Store {
    pub fn update_preset_configuration(
        &self,
        name: &str,
        version: &str,
        configuration: Configuration,
    ) -> PResult<Configuration> {
        if !valid_name(name) || !valid_name(version) {
            return Err(fault(400, "invalid_preset"));
        }
        self.transaction(|tx| {
            let template: String = tx.query_row(
                "SELECT body FROM presets WHERE name=? AND version=? AND retired=0",
                params![name, version], |row| row.get(0)
            ).optional()?.ok_or_else(|| fault(404, "preset_not_found"))?;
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
            if configuration.tools.as_ref().is_some_and(|tools| {
                tools.len() > 4 || tools.iter().any(|tool| !matches!(tool.as_str(), "read" | "write" | "edit" | "bash"))
            }) {
                return Err(fault(400, "invalid_preset_tools"));
            }
            if let Some(model) = &configuration.model {
                model_provider_in(tx, model)?;
            }
            let snapshot = apply(tx, serde_json::from_str(&template)?, &configuration)?;
            core(&snapshot)?.validate()?;
            parameter_contract(&snapshot)?;
            let body = serde_json::to_string(&configuration)?;
            if body.len() > crate::limits::PRESET_WORKER_CONFIG_BYTES {
                return Err(fault(400, "preset_configuration_too_large"));
            }
            tx.execute(
                "INSERT INTO settings(key,value,updated_at) VALUES(?,?,?)
                 ON CONFLICT(key) DO UPDATE SET value=excluded.value,updated_at=excluded.updated_at",
                params![key(name, version), body, now()],
            )?;
            Ok(configuration)
        })
    }

    pub fn preset_configuration(&self, name: &str, version: &str) -> PResult<Configuration> {
        self.transaction(|tx| {
            Ok(saved_configuration(tx, name, version)?
                .map(serde_json::from_value)
                .transpose()?
                .unwrap_or_default())
        })
    }

    pub fn preset_model(&self, choice: &ModelChoice) -> PResult<ant3_models::Provider> {
        self.transaction(|tx| model_provider_in(tx, choice))
    }
}

fn key(name: &str, version: &str) -> String {
    format!("preset-configuration:{name}@{version}")
}

fn model_provider_in(tx: &Transaction<'_>, choice: &ModelChoice) -> PResult<ant3_models::Provider> {
    let (protocol, base, key, models): (String, String, String, String) = tx
        .query_row(
            "SELECT protocol,base_url,api_key,models FROM model_services WHERE id=?",
            [&choice.service],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .optional()?
        .ok_or_else(|| fault(404, "preset_model_service_not_found"))?;
    if !serde_json::from_str::<Vec<String>>(&models)?.contains(&choice.model) {
        return Err(fault(400, "preset_model_not_available"));
    }
    Ok(ant3_models::Provider::new(
        serde_json::from_value(json!(protocol))?,
        choice.model.clone(),
        base,
        key,
    )?)
}

pub(crate) fn saved_configuration(
    tx: &Transaction<'_>,
    name: &str,
    version: &str,
) -> PResult<Option<Value>> {
    tx.query_row(
        "SELECT value FROM settings WHERE key=?",
        [key(name, version)],
        |row| row.get::<_, String>(0),
    )
    .optional()?
    .map(|body| serde_json::from_str(&body).map_err(Into::into))
    .transpose()
}

pub(crate) fn remove(tx: &Transaction<'_>, name: &str, version: &str) -> PResult<()> {
    tx.execute("DELETE FROM settings WHERE key=?", [key(name, version)])?;
    Ok(())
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
        if plugins.len() > crate::limits::PRESET_PLUGIN_COUNT || plugins.iter().any(|plugin| !ids.insert(&plugin.id)) {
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
    if let (Some(name), Some(version)) =
        (definition["name"].as_str(), definition["version"].as_str())
        && let Some(value) = saved_configuration(tx, name, version)?
    {
        definition = apply(tx, definition, &serde_json::from_value(value.clone())?)?;
        definition["configuration"] = value;
    }
    instantiate(definition, parameters)
}
