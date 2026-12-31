//! Immutable single-parent publication, capability locks and instance parameters.
mod config;
pub use config::PresetPatch;
mod types;
use ant3_plugin_api::execution::{Configuration, PluginRef};
pub use types::{Bundle, Preset};
mod schema;
pub(crate) use config::instantiate_configured_storage;

use crate::core_host::roles::AntKind;
use crate::store::Store;
use ant3_models::Protocol;
use ant3_plugin_api::identity::valid_name;
use ant3_storage::error::{PResult, fault};
use ant3_storage::now;
use schema::{check_schema, validate_value};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use std::collections::BTreeSet;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Parent {
    name: String,
    version: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Draft {
    name: String,
    version: String,
    extends: Option<Parent>,
    purpose: Option<String>,
    objective: Option<String>,
    instructions: Option<String>,
    protocol: Option<Protocol>,
    plugin: Option<PluginRef>,
    plugins: Option<Vec<PluginRef>>,
    parameters_schema: Option<Value>,
    parameter_defaults: Option<Map<String, Value>>,
    configuration: Option<Configuration>,
}

/// Read legacy single bindings and current ordered multi-bindings uniformly.
pub(crate) fn is_retired(snapshot: &Value) -> bool {
    (snapshot["name"].as_str(), snapshot["version"].as_str())
        == (
            Some(AntKind::LEGACY_DEFAULT.0),
            Some(AntKind::LEGACY_DEFAULT.1),
        )
        || snapshot["protocol"] == "codex-cli"
        || snapshot["codex_cli"] == true
        || snapshot["plugin"]["id"] == "external.codex"
        || ant3_plugin_api::execution::bindings(snapshot)
            .iter()
            .any(|binding| binding["id"] == "external.codex" || binding["kind"] == "process")
        || snapshot["configuration"]["plugins"]
            .as_array()
            .is_some_and(|plugins| {
                plugins
                    .iter()
                    .any(|plugin| plugin["id"] == "external.codex")
            })
}

fn ensure_active(snapshot: &Value) -> PResult<()> {
    if is_retired(snapshot) {
        return Err(fault(410, "preset_retired"));
    }
    Ok(())
}

fn core(snapshot: &Value) -> PResult<Preset> {
    let mut value = snapshot.clone();
    value
        .as_object_mut()
        .ok_or_else(|| fault(500, "invalid_preset_snapshot"))?
        .retain(|key, _| {
            [
                "name",
                "version",
                "purpose",
                "objective",
                "instructions",
                "protocol",
                "plugin",
            ]
            .contains(&key.as_str())
        });
    Ok(serde_json::from_value(value)?)
}
pub(crate) fn lock_plugin_storage(store: &Store, reference: &PluginRef) -> PResult<Value> {
    if reference.id == "external.codex" {
        return Err(fault(410, "preset_retired"));
    }
    if let Some(package) = crate::organization::package(&reference.id) {
        return if package["version"] == reference.version {
            Ok(package)
        } else {
            Err(fault(404, "plugin_not_found"))
        };
    }
    if !valid_name(&reference.id) || !valid_name(&reference.version) {
        return Err(fault(400, "invalid_plugin_reference"));
    }
    if let Some((body, digest)) = store
        .database()
        .prompt_bundle(&reference.id, &reference.version)?
    {
        let mut value: Value = serde_json::from_str(&body)?;
        value["digest"] = digest.into();
        return Ok(value);
    }
    Err(fault(404, "plugin_not_found"))
}
fn template(text: &str, mut replace: impl FnMut(&str) -> PResult<String>) -> PResult<String> {
    let mut remaining = text;
    let mut output = String::new();
    while let Some(start) = remaining.find("{{") {
        let prefix = &remaining[..start];
        if prefix.contains("}}") {
            return Err(fault(400, "invalid_parameter_template"));
        }
        output.push_str(prefix);
        let tail = &remaining[start + 2..];
        let end = tail
            .find("}}")
            .ok_or_else(|| fault(400, "invalid_parameter_template"))?;
        let key = tail[..end].trim();
        if !valid_name(key) {
            return Err(fault(400, "invalid_parameter_template"));
        }
        output.push_str(&replace(key)?);
        remaining = &tail[end + 2..];
    }
    if remaining.contains("}}") {
        return Err(fault(400, "invalid_parameter_template"));
    }
    output.push_str(remaining);
    Ok(output)
}
fn parameter_contract(snapshot: &Value) -> PResult<()> {
    let defaults = snapshot
        .get("parameter_defaults")
        .and_then(Value::as_object);
    let Some(schema) = snapshot.get("parameters_schema") else {
        if defaults.is_some_and(|d| !d.is_empty()) {
            return Err(fault(400, "parameters_schema_required"));
        }
        for field in ["purpose", "objective", "instructions"] {
            template(snapshot[field].as_str().unwrap_or_default(), |_| {
                Err(fault(400, "unknown_template_parameter"))
            })?;
        }
        return Ok(());
    };
    check_schema(schema).map_err(|_| fault(400, "invalid_parameters_schema"))?;
    if schema["type"] != "object" || schema["additionalProperties"] != false {
        return Err(fault(400, "parameters_schema_must_be_closed_object"));
    }
    let properties = schema["properties"]
        .as_object()
        .ok_or_else(|| fault(400, "invalid_parameters_schema"))?;
    if properties.len() > crate::limits::PRESET_PARAMETER_COUNT
        || properties.keys().any(|k| !valid_name(k))
    {
        return Err(fault(400, "invalid_parameter_names"));
    }
    if let Some(defaults) = defaults {
        if serde_json::to_vec(defaults)?.len() > crate::limits::PRESET_PARAMETERS_BYTES {
            return Err(fault(400, "parameters_too_large"));
        }
        for (key, value) in defaults {
            let schema = properties
                .get(key)
                .ok_or_else(|| fault(400, "unknown_default_parameter"))?;
            validate_value(schema, value).map_err(|_| fault(400, "invalid_default_parameter"))?;
        }
    }
    for field in ["purpose", "objective", "instructions"] {
        template(snapshot[field].as_str().unwrap_or_default(), |key| {
            if !properties.contains_key(key) {
                return Err(fault(400, "unknown_template_parameter"));
            }
            // A referenced parameter must always have a value at instantiation.
            if !defaults.is_some_and(|d| d.contains_key(key))
                && !schema["required"]
                    .as_array()
                    .is_some_and(|a| a.iter().any(|v| v == key))
            {
                return Err(fault(
                    400,
                    "template_parameter_must_be_required_or_defaulted",
                ));
            }
            Ok(String::new())
        })?;
    }
    Ok(())
}

/// Resolve parameters once before fleet admission. Replacements are literal and never re-expanded.
pub fn instantiate(mut snapshot: Value, supplied: &Map<String, Value>) -> PResult<Value> {
    ensure_active(&snapshot)?;
    let mut parameters = snapshot
        .get("parameter_defaults")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    parameters.extend(supplied.clone());
    if serde_json::to_vec(&parameters)?.len() > crate::limits::PRESET_PARAMETERS_BYTES {
        return Err(fault(400, "parameters_too_large"));
    }
    if let Some(schema) = snapshot.get("parameters_schema") {
        validate_value(schema, &Value::Object(parameters.clone()))
            .map_err(|_| fault(400, "invalid_instance_parameters"))?;
    } else if !parameters.is_empty() {
        return Err(fault(400, "parameters_not_declared"));
    }
    for field in ["purpose", "objective", "instructions"] {
        let rendered = template(snapshot[field].as_str().unwrap_or_default(), |key| {
            let value = parameters
                .get(key)
                .ok_or_else(|| fault(400, "missing_template_parameter"))?;
            Ok(value
                .as_str()
                .map(str::to_owned)
                .unwrap_or_else(|| value.to_string()))
        })?;
        snapshot[field] = rendered.into();
    }
    core(&snapshot)?.validate()?;
    if snapshot.get("parameters_schema").is_some() {
        snapshot["parameters"] = parameters.into();
    }
    Ok(snapshot)
}

fn builtin_definition(kind: AntKind) -> (&'static str, &'static str, &'static str) {
    match kind {
        AntKind::Queen => (
            "蚁后（Queen）：蚁群的基础预设。",
            "自主选择获准的工具完成请求，核实结果并说明限制。",
            "Choose the permitted tools needed to deliver the request. Work within the assigned scope, adapt when a method fails, and verify the result.",
        ),
        AntKind::Worker => (
            "工蚁（Worker）：执行蚁群的常规任务。",
            "按验收条件交付任务结果，并保留可供独立验收的证据。",
            "Claim your assigned work, use the available tools within its scope, and deliver the result with evidence and any remaining limitations.",
        ),
        AntKind::Soldier => (
            "兵蚁（Soldier）：执行通用任务，审查安全与权限边界。",
            "按要求交付并核实结果。独立验收时依据冻结证据判断是否达标。",
            "Complete the assigned task using permitted tools and verify the result. Check scope, authorization, unsafe side effects and sensitive data exposure. For review requests, inspect the evidence and report concrete findings without changing the subject unless asked. Only a separate, assigned board audit may issue an independent verdict, based solely on frozen evidence. Report unknown for checks that cannot be established.",
        ),
    }
}

// Upgrade unchanged bundled text before applying user overrides. Keep published
// definitions and snapshots of already running instances immutable.
fn refresh_default_role(definition: &mut Value) {
    let (name, version) = AntKind::Soldier.preset();
    if definition["name"] == name && definition["version"] == version {
        let (purpose, objective, instructions) = builtin_definition(AntKind::Soldier);
        if definition["purpose"] == "兵蚁（Soldier）：独立验收结果，检查安全与权限边界。"
        {
            definition["purpose"] = json!(purpose);
        }
        if definition["objective"] == "根据冻结证据核对交付、验收条件和涉及的操作边界。"
        {
            definition["objective"] = json!(objective);
        }
        if definition["instructions"]
            == "Check the claimed deliverables against the acceptance criteria. Look for evidence of actions beyond the task's scope or authority, unsafe side effects, and sensitive information exposure. Cite concrete evidence for any finding and report unknown if a required check cannot be established."
        {
            definition["instructions"] = json!(instructions);
        }
        return;
    }
    let (name, version) = AntKind::Queen.preset();
    if definition["name"] != name || definition["version"] != version {
        return;
    }
    let (_, objective, instructions) = builtin_definition(AntKind::Queen);
    if definition["objective"] == "使用实例工作区的基础读写能力完成简单请求。"
    {
        definition["objective"] = json!(objective);
    }
    if definition["instructions"]
        == "Read, write or edit text within your own workspace. Keep work within the supplied scope and report the result."
    {
        definition["instructions"] = json!(instructions);
    }
}

impl Store {
    pub fn preset_catalog(&self, language: crate::language::Language) -> PResult<Vec<Value>> {
        let _ = self.database().ensure_initial_colony(ant3_storage::now());
        let ant_counts = self.database().preset_ant_counts()?;
        let mut presets = self.list("presets")?;
        for preset in &mut presets {
            let key = (
                preset["name"].as_str().unwrap_or_default().to_owned(),
                preset["version"].as_str().unwrap_or_default().to_owned(),
            );
            let counts = ant_counts.get(&key).copied().unwrap_or_default();
            preset["ants"] = json!({
                "alive": counts.alive,
                "ready": counts.ready,
                "busy": counts.busy,
                "dead": counts.dead,
            });
            refresh_default_role(&mut preset["definition"]);
            config::refresh_organization_locks(&mut preset["definition"]);
            if let Some(skills) = preset
                .get_mut("configuration")
                .and_then(|config| config.get_mut("skills"))
                .and_then(Value::as_array_mut)
            {
                skills.retain(|skill| skill != "writing");
            }
            let Some(kind) = AntKind::ALL.into_iter().find(|kind| {
                let (name, version) = kind.preset();
                preset["name"] == name && preset["version"] == version
            }) else {
                continue;
            };
            let (purpose, objective, _) = builtin_definition(kind);
            for (field, original) in [("purpose", purpose), ("objective", objective)] {
                if preset["definition"][field] == original {
                    preset["definition"][field] = Value::from(language.text(original));
                }
            }
        }
        Ok(presets)
    }

    pub fn seed_builtin_presets(&self, protocol: &Protocol) -> PResult<()> {
        let (old, version) = AntKind::LEGACY_QUEEN;
        let (queen, _) = AntKind::Queen.preset();
        self.database()
            .seed_builtin_preset_compat(old, queen, version)?;
        for kind in AntKind::ALL {
            let (name, version) = kind.preset();
            let exists = self.database().preset_exists(name, version)?;
            if exists {
                continue;
            }
            let (purpose, objective, instructions) = builtin_definition(kind);
            self.publish(Preset {
                name: name.into(),
                version: version.into(),
                purpose: purpose.into(),
                objective: objective.into(),
                instructions: instructions.into(),
                protocol: protocol.clone(),
                plugin: None,
            })?;
        }
        self.database().ensure_initial_colony(ant3_storage::now())?;
        Ok(())
    }

    pub fn list_ants(&self) -> PResult<Vec<ant3_storage::repositories::ants::AntRecord>> {
        self.database().ensure_initial_colony(ant3_storage::now())?;
        self.database().list_ants()
    }

    pub fn hatch_ant(
        &self,
        preset_name: &str,
        preset_version: Option<&str>,
    ) -> PResult<ant3_storage::repositories::ants::AntRecord> {
        self.database().hatch_ant(preset_name, preset_version, ant3_storage::now())
    }

    pub fn retire_ant(
        &self,
        ant_id: &str,
    ) -> PResult<ant3_storage::repositories::ants::AntRecord> {
        self.database().retire_ant(ant_id, ant3_storage::now())
    }

    pub fn publish_definition(&self, input: Value) -> PResult<Value> {
        self.publish_checked(input, |_| Ok(()))
    }
    // 版本不可变意味着没有"修改"，删除是唯一的出口。仍被进行中的任务、活跃实例
    // 或待执行的质检计划占用的版本拒绝删除；否则先清理闲置待命实例与 Agent 池，
    // 再软退役版本，保留历史快照、外键引用与经验记录。
    pub fn delete_preset(&self, name: &str, version: &str) -> PResult<Value> {
        if AntKind::from_preset(name, version).is_some() {
            return Err(fault(409, "builtin_preset"));
        }
        let result = self.database().delete_preset(name, version)?;
        Ok(json!({
            "deleted":true,
            "retired":true,
            "name":name,
            "version":version,
            "terminated_instances":result.terminated_instances,
            "terminated_fleets":result.terminated_fleets
        }))
    }
    pub fn publish_checked(
        &self,
        input: Value,
        validate_protocol: impl FnOnce(&Protocol) -> PResult<()>,
    ) -> PResult<Value> {
        if input.as_object().is_some_and(|fields| {
            fields
                .iter()
                .any(|(key, value)| key != "plugin" && value.is_null())
        }) {
            return Err(fault(400, "preset_field_cannot_be_null"));
        }
        let draft: Draft = serde_json::from_value(input.clone())
            .map_err(|_| fault(400, "invalid_preset_definition"))?;
        if !valid_name(&draft.name) || !valid_name(&draft.version) {
            return Err(fault(400, "invalid_preset"));
        }
        ensure_active(&input)?;
        if let Some((body, retired)) = self.database().preset_record(&draft.name, &draft.version)? {
            if retired {
                return Err(fault(410, "preset_retired"));
            }
            let stored: Value = serde_json::from_str(&body)?;
            let legacy = serde_json::to_value(core(&stored)?)?;
            if stored.get("publication").unwrap_or(&legacy) != &input {
                return Err(fault(409, "preset_version_immutable"));
            }
            return Ok(stored);
        }
        let mut snapshot = if let Some(parent) = &draft.extends {
            if !valid_name(&parent.name)
                || !valid_name(&parent.version)
                || (parent.name == draft.name && parent.version == draft.version)
            {
                return Err(fault(400, "invalid_preset_parent"));
            }
            let body = self
                .database()
                .active_definition(&parent.name, &parent.version)?
                .ok_or_else(|| fault(404, "parent_preset_not_found"))?;
            serde_json::from_str(&body)?
        } else {
            json!({"plugin":null})
        };
        let mut lineage = snapshot
            .get("lineage")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        if let Some(parent) = &draft.extends {
            lineage.push(json!({"name":parent.name,"version":parent.version}));
            if lineage.len() > crate::limits::PRESET_INHERITANCE_DEPTH
                || lineage
                    .iter()
                    .any(|p| p["name"] == draft.name && p["version"] == draft.version)
            {
                return Err(fault(400, "preset_inheritance_depth_or_cycle"));
            }
        }
        snapshot["name"] = draft.name.clone().into();
        snapshot["version"] = draft.version.clone().into();
        snapshot.as_object_mut().unwrap().remove("ant_kind");
        if let Some(kind) = AntKind::from_preset(&draft.name, &draft.version) {
            snapshot["ant_kind"] = serde_json::to_value(kind)?;
        }
        for (field, value) in [
            ("purpose", draft.purpose.as_ref()),
            ("objective", draft.objective.as_ref()),
            ("instructions", draft.instructions.as_ref()),
        ] {
            if let Some(value) = value {
                snapshot[field] = value.clone().into();
            }
            if !snapshot[field].is_string() {
                return Err(fault(400, "preset_field_required"));
            }
        }
        if let Some(protocol) = &draft.protocol {
            snapshot["protocol"] = serde_json::to_value(protocol)?;
        }
        if snapshot.get("protocol").is_none() {
            return Err(fault(400, "preset_protocol_required"));
        }
        if input.get("plugin").is_some() && draft.plugins.is_some() {
            return Err(fault(400, "ambiguous_plugin_bindings"));
        }
        let replacing = input.get("plugin").is_some() || draft.plugins.is_some();
        let references: Vec<PluginRef> = if let Some(plugins) = &draft.plugins {
            plugins.clone()
        } else if replacing {
            draft.plugin.clone().into_iter().collect()
        } else {
            ant3_plugin_api::execution::bindings(&snapshot)
                .into_iter()
                .map(|p| serde_json::from_value(json!({"id":p["id"],"version":p["version"]})))
                .collect::<Result<_, _>>()?
        };
        if references.len() > crate::limits::PRESET_PLUGIN_COUNT {
            return Err(fault(400, "too_many_plugin_bindings"));
        }
        let mut ids = BTreeSet::new();
        let mut locks = Vec::new();
        let mut tool_names = BTreeSet::new();
        let mut instruction_bytes = 0;
        for reference in &references {
            if !ids.insert(&reference.id) {
                return Err(fault(400, "duplicate_plugin_binding"));
            }
            let lock = lock_plugin_storage(self, reference)?;
            instruction_bytes += lock["instructions"].as_str().unwrap_or_default().len();
            if lock["kind"] == "organization" || lock["kind"] == "builtin" {
                for tool in lock["tools"].as_array().unwrap() {
                    if !tool_names.insert(tool["name"].as_str().unwrap().to_owned()) {
                        return Err(fault(400, "plugin_tool_name_collision"));
                    }
                }
            }
            locks.push(lock);
        }
        if instruction_bytes > crate::limits::PRESET_PLUGIN_INSTRUCTIONS_BYTES
            || tool_names.len() > crate::limits::PRESET_TOOL_COUNT
        {
            return Err(fault(400, "preset_capability_limit"));
        }
        let object = snapshot
            .as_object_mut()
            .ok_or_else(|| fault(500, "invalid_preset_snapshot"))?;
        for key in [
            "plugin_snapshot",
            "plugin_snapshots",
            "plugins",
            "extends",
            "lineage",
            "publication",
        ] {
            object.remove(key);
        }
        snapshot["plugin"] = if references.len() == 1 {
            serde_json::to_value(&references[0])?
        } else {
            Value::Null
        };
        if locks.len() == 1 {
            snapshot["plugin_snapshot"] = locks.remove(0);
        } else if !locks.is_empty() {
            snapshot["plugins"] = serde_json::to_value(&references)?;
            snapshot["plugin_snapshots"] = locks.into();
        }
        if let Some(schema) = &draft.parameters_schema {
            snapshot["parameters_schema"] = schema.clone();
        }
        if let Some(defaults) = &draft.parameter_defaults {
            snapshot["parameter_defaults"] = defaults.clone().into();
        }
        let preset = core(&snapshot)?;
        preset.validate()?;
        parameter_contract(&snapshot)?;
        validate_protocol(&preset.protocol)?;
        if let Some(parent) = &draft.extends {
            snapshot["extends"] = json!({"name":parent.name,"version":parent.version});
            snapshot["lineage"] = lineage.into();
        }
        snapshot["publication"] = input.clone();
        let body = serde_json::to_string(&snapshot)?;
        if body.len() > crate::limits::PRESET_SNAPSHOT_BYTES {
            return Err(fault(400, "preset_snapshot_too_large"));
        }
        let configuration_body = draft
            .configuration
            .as_ref()
            .map(|configuration| {
                config::prepare_configuration_storage(
                    self,
                    &draft.name,
                    &draft.version,
                    &body,
                    configuration.clone(),
                )
                .map(|(_, body)| body)
            })
            .transpose()?;
        let event_body = json!({
            "version":draft.version,
            "extends":snapshot.get("extends"),
            "bindings":references.len()
        });
        let result = self.database().publish_preset(
            &draft.name,
            &draft.version,
            &body,
            configuration_body.as_deref(),
            &event_body,
            now(),
        )?;
        if result.retired {
            return Err(fault(410, "preset_retired"));
        }
        if !result.inserted {
            let stored: Value = serde_json::from_str(&result.body)?;
            let legacy = serde_json::to_value(core(&stored)?)?;
            if stored.get("publication").unwrap_or(&legacy) != &input {
                return Err(fault(409, "preset_version_immutable"));
            }
            return Ok(stored);
        }
        Ok(snapshot)
    }
}

pub fn runtime_preset(snapshot: &Value) -> PResult<Preset> {
    ensure_active(snapshot)?;
    core(snapshot)
}

impl Store {
    pub fn publish(&self, preset: Preset) -> PResult<Value> {
        self.publish_definition(serde_json::to_value(preset)?)
    }
}
