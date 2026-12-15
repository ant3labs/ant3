use super::*;
use std::sync::Arc;

pub use ant3_domain::presets::{AgentChoice, Configuration, ModelChoice};

impl Store {
    pub fn configured_preset_provider(
        &self,
        configuration: &Configuration,
        models: &ant3_models::Models,
        preset: &Preset,
    ) -> PResult<Arc<ant3_models::Provider>> {
        match &configuration.model {
            Some(choice) => self.preset_model(choice),
            None => Ok(models.worker_provider(preset)?),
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
        self.transaction(|tx| {
            let template: String = tx.query_row(
                "SELECT body FROM presets WHERE name=? AND version=? AND retired=0",
                params![name, version], |row| row.get(0)
            ).optional()?.ok_or_else(|| fault(404, "preset_not_found"))?;
            save_configuration(self, tx, name, version, &template, configuration)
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

    pub fn preset_model(&self, choice: &ModelChoice) -> PResult<Arc<ant3_models::Provider>> {
        self.transaction(|tx| model_provider_in(self, tx, choice))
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
        groups.len() > Configuration::TOOL_GROUPS.len() ||
        groups.iter().any(|group| !Configuration::TOOL_GROUPS.iter().any(|(id,_)| group==id))
    }) { return Err(fault(400,"invalid_preset_tools")); }
    if configuration.tools.as_ref().is_some_and(|tools| {
        tools.len() > Configuration::WORKSPACE_TOOLS.len()
            || tools.iter().any(|tool| !Configuration::WORKSPACE_TOOLS.contains(&tool.as_str()))
    }) {
        return Err(fault(400, "invalid_preset_tools"));
    }
    let options = Configuration::skill_options(AntKind::from_preset(name, version));
    let custom = crate::board::management::names(tx)?;
    if configuration.skills.as_ref().is_some_and(|skills| {
        skills.len() > options.len() + custom.len() || skills.iter().any(|skill| !options.contains(&skill.as_str()) && !custom.contains(skill))
            || skills.iter().collect::<std::collections::BTreeSet<_>>().len() != skills.len()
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
    tx.execute(
        "INSERT INTO settings(key,value,updated_at) VALUES(?,?,?)
         ON CONFLICT(key) DO UPDATE SET value=excluded.value,updated_at=excluded.updated_at",
        params![key(name, version), body, now()],
    )?;
    refresh_wandering_models(tx)?;
    Ok(configuration)
}

// Wandering fleets are reusable stock. Preserve locked plugins, parameters and
// the snapshot of every leased instance, including queued and suspended work.
pub(crate) fn refresh_wandering_models(tx: &Transaction<'_>) -> PResult<()> {
    tx.execute(
        "UPDATE fleets AS f SET snapshot=json_set(f.snapshot,'$.configuration.model',json_extract(s.value,'$.model'))
         FROM settings s WHERE f.wandering=1 AND f.state!='terminated'
         AND s.key='preset-configuration:' || f.preset_name || '@' || f.preset_version
         AND (json_extract(f.snapshot,'$.configuration.model.service') IS NOT json_extract(s.value,'$.model.service')
           OR json_extract(f.snapshot,'$.configuration.model.model') IS NOT json_extract(s.value,'$.model.model'))",
        [],
    )?;
    tx.execute(
        "UPDATE instances AS i SET snapshot=f.snapshot FROM fleets f
         WHERE f.id=i.fleet_id AND f.wandering=1 AND i.state='ready' AND i.snapshot!=f.snapshot",
        [],
    )?;
    Ok(())
}

fn key(name: &str, version: &str) -> String {
    format!("preset-configuration:{name}@{version}")
}

fn model_provider_in(
    store: &Store,
    tx: &Transaction<'_>,
    choice: &ModelChoice,
) -> PResult<Arc<ant3_models::Provider>> {
    let saved: Option<(String, String, String, String)> = tx
        .query_row(
            "SELECT protocol,base_url,api_key,models FROM model_services WHERE id=?",
            [&choice.service],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .optional()?;
    let Some((protocol, base, key, models)) = saved else {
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
    Ok(Arc::new(ant3_models::Provider::new(
        serde_json::from_value(json!(protocol))?,
        choice.model.clone(),
        base,
        key,
    )?))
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

// Model services, executors, plugins and device permissions are never imported.
// Defer settings for an unknown preset or a skill not installed on this device.
pub fn apply_workshop_options(tx:&Transaction<'_>,name:&str,version:&str,options:Configuration)->PResult<bool>{
    let Some(template)=tx.query_row("SELECT body FROM presets WHERE name=? AND version=? AND retired=0",
        params![name,version],|r|r.get::<_,String>(0)).optional()? else{return Ok(false)};
    let mut current:Configuration=saved_configuration(tx,name,version)?.map(serde_json::from_value).transpose()?.unwrap_or_default();
    current.skills=options.skills;
    current.tools=options.tools;
    current.tool_groups=options.tool_groups;
    let groups=Configuration::TOOL_GROUPS;
    if current.tool_groups.as_ref().is_some_and(|v|v.iter().any(|s|!groups.iter().any(|(n,_)|*n==s))) ||
        current.tools.as_ref().is_some_and(|v|v.iter().any(|s|!Configuration::WORKSPACE_TOOLS.contains(&s.as_str()))) {return Ok(false)}
    let builtin=Configuration::skill_options(AntKind::from_preset(name,version));
    let local=crate::board::management::names(tx)?;
    if current.skills.as_ref().is_some_and(|v|v.iter().any(|s|!builtin.contains(&s.as_str())&&!local.contains(s))) {return Ok(false)}
    let body=serde_json::to_string(&current)?;
    if body.len()>crate::limits::PRESET_WORKER_CONFIG_BYTES || apply(tx,serde_json::from_str(&template)?,&current).is_err(){return Ok(false)}
    tx.execute("INSERT INTO settings(key,value,updated_at) VALUES(?,?,?) ON CONFLICT(key) DO UPDATE SET value=excluded.value,updated_at=excluded.updated_at",params![key(name,version),body,now()])?;
    Ok(true)
}
