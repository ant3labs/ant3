//! Built-in plugin catalog, activation rules, declarative settings and MCP connections.
use crate::builtin_manifests::builtin_registry;
use crate::store::Store;
use ant3_plugin_api::contribution::{SettingsFieldKind, SettingsScope};
use ant3_plugin_api::identity::valid_name;
use ant3_storage::error::{PResult, fault};
use ant3_storage::now;
use ant3_storage::repositories::mcp_connections::{
    McpConnectionRecord, McpConnectionWrite, McpTransport,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;

struct PluginCategory {
    id: &'static str,
    title: &'static str,
    description: &'static str,
}

const CATEGORIES: &[PluginCategory] = &[
    PluginCategory {
        id: "harnesses",
        title: "Harness",
        description: "内置原生 Harness 与 ACP 外部智能体执行内核，两者互斥。",
    },
    PluginCategory {
        id: "integrations",
        title: "集成",
        description: "连接外部服务，把远端能力导入本机执行环境。",
    },
    PluginCategory {
        id: "knowledge",
        title: "知识",
        description: "已授权工作区索引与工作坊知识检索。",
    },
    PluginCategory {
        id: "memory",
        title: "记忆",
        description: "导入历史和记忆召回能力。",
    },
    PluginCategory {
        id: "observers",
        title: "观测",
        description: "任务执行事件与 Trace 上报。",
    },
    PluginCategory {
        id: "skills",
        title: "技能包",
        description: "预置工作流技能与参考资源。",
    },
    PluginCategory {
        id: "tools",
        title: "工具",
        description: "可供执行内核装配的内置工具插件。",
    },
];

pub fn acp_executor_ids_from_preferences(store: &Store) -> PResult<Vec<String>> {
    let Some(saved) = store.database().setting_raw("acp_providers")? else {
        return Ok(Vec::new());
    };
    let Ok(providers) = serde_json::from_str::<Vec<Value>>(&saved) else {
        return Ok(Vec::new());
    };
    Ok(providers
        .iter()
        .filter_map(|provider| {
            let id = provider["id"].as_str()?.trim();
            if id.is_empty()
                || !valid_name(id)
                || provider["enabled"] != Value::Bool(true)
                || provider["command"]
                    .as_str()
                    .is_none_or(|command| command.trim().is_empty() || command.contains('\0'))
            {
                return None;
            }
            let args_ok = provider["args"].as_array().is_none_or(|args| {
                args.iter()
                    .all(|arg| arg.as_str().is_some_and(|arg| !arg.contains('\0')))
            });
            let env_ok = provider["inherit_env"].as_array().is_none_or(|names| {
                names.iter().all(|name| {
                    name.as_str().is_some_and(|name| {
                        !name.is_empty()
                            && name
                                .bytes()
                                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
                    })
                })
            });
            (args_ok && env_ok).then(|| id.to_owned())
        })
        .collect())
}

fn readiness_configured(readiness: Option<&str>, acp_configured: bool) -> bool {
    match readiness {
        None => true,
        Some("acp_executor") => acp_configured,
        Some(_) => false,
    }
}

fn plugin_in_development(manifest: &ant3_plugin_api::PluginManifest) -> bool {
    manifest.readiness.as_deref() == Some("development")
}

impl Store {
    pub fn builtin_plugin_states(&self) -> PResult<BTreeMap<String, bool>> {
        let registry = builtin_registry()?;
        let stored = self.database().builtin_plugin_states()?;
        let mut states = BTreeMap::new();
        for manifest in registry.manifests() {
            let enabled = !plugin_in_development(manifest)
                && stored
                    .get(&manifest.id)
                    .copied()
                    .unwrap_or(manifest.default_enabled);
            states.insert(manifest.id.clone(), enabled);
        }
        let mut groups: BTreeMap<&str, Vec<&ant3_plugin_api::PluginManifest>> = BTreeMap::new();
        for manifest in registry.manifests() {
            if let Some(group) = manifest.exclusive_group.as_deref() {
                groups.entry(group).or_default().push(manifest);
            }
        }
        for members in groups.into_values() {
            let available = members
                .iter()
                .copied()
                .filter(|manifest| !plugin_in_development(manifest))
                .collect::<Vec<_>>();
            let explicitly_enabled = available
                .iter()
                .copied()
                .find(|manifest| stored.get(&manifest.id).copied() == Some(true));
            let active = explicitly_enabled.or_else(|| {
                available
                    .iter()
                    .copied()
                    .find(|manifest| manifest.default_enabled)
            });
            for manifest in members {
                states.insert(
                    manifest.id.clone(),
                    active.is_some_and(|active| active.id == manifest.id),
                );
            }
        }
        Ok(states)
    }

    pub fn plugin_enabled(&self, id: &str) -> PResult<bool> {
        self.builtin_plugin_states()?
            .get(id)
            .copied()
            .ok_or_else(|| fault(404, "plugin_not_found"))
    }

    pub fn require_plugin_enabled(&self, id: &str) -> PResult<()> {
        if self.plugin_enabled(id)? {
            Ok(())
        } else {
            Err(fault(409, "plugin_disabled"))
        }
    }

    pub fn contribution_owner(&self, kind: &str, id: &str) -> PResult<Option<String>> {
        let registry = builtin_registry()?;
        let owner = match kind {
            "action" => registry.action_owner(id),
            "tool" => registry.tool_owner(id),
            _ => None,
        };
        Ok(owner.map(str::to_owned))
    }

    pub fn contribution_active(&self, kind: &str, id: &str) -> PResult<bool> {
        match self.contribution_owner(kind, id)? {
            Some(owner) => self.plugin_enabled(&owner),
            None => Ok(false),
        }
    }

    pub fn require_contribution_active(&self, kind: &str, id: &str) -> PResult<()> {
        if self.contribution_active(kind, id)? {
            Ok(())
        } else {
            Err(fault(409, "plugin_disabled"))
        }
    }

    pub fn plugin_catalog(&self, acp_executors: &[String]) -> PResult<Value> {
        let registry = builtin_registry()?;
        let states = self.builtin_plugin_states()?;
        let acp_configured = !acp_executors.is_empty();
        let plugins = registry
            .manifests()
            .iter()
            .map(|manifest| {
                let development = plugin_in_development(manifest);
                let enabled = states
                    .get(&manifest.id)
                    .copied()
                    .unwrap_or(manifest.default_enabled);
                let requires_configuration = manifest.readiness.is_some();
                let configured =
                    readiness_configured(manifest.readiness.as_deref(), acp_configured);
                let status = if development {
                    "development"
                } else if enabled {
                    "active"
                } else if requires_configuration && !configured {
                    "needs_configuration"
                } else {
                    "disabled"
                };
                json!({
                    "id": manifest.id,
                    "category": manifest.category,
                    "name": if manifest.title.trim().is_empty() { manifest.id.as_str() } else { manifest.title.as_str() },
                    "version": manifest.version,
                    "description": manifest.description,
                    "enabled": enabled,
                    "default_enabled": manifest.default_enabled,
                    "toggleable": !manifest.locked && !development,
                    "locked": manifest.locked,
                    "requires_configuration": requires_configuration,
                    "configured": configured,
                    "configuration": manifest.configuration,
                    "contributions": manifest.contributions.kinds(),
                    "status": status,
                })
            })
            .collect::<Vec<_>>();
        let mut categories = CATEGORIES
            .iter()
            .map(|category| {
                json!({
                    "id": category.id,
                    "title": category.title,
                    "description": category.description,
                })
            })
            .collect::<Vec<_>>();
        let known: std::collections::BTreeSet<_> = CATEGORIES.iter().map(|item| item.id).collect();
        let mut extra = std::collections::BTreeSet::new();
        for manifest in registry.manifests() {
            if !known.contains(manifest.category.as_str())
                && extra.insert(manifest.category.clone())
            {
                categories.push(json!({
                    "id": manifest.category,
                    "title": manifest.category,
                    "description": "",
                }));
            }
        }
        Ok(json!({
            "categories": categories,
            "plugins": plugins,
            "acp": {
                "configured": acp_configured,
                "executors": acp_executors,
            },
        }))
    }

    pub fn set_plugin_enabled(&self, id: &str, enabled: bool, acp_configured: bool) -> PResult<()> {
        let registry = builtin_registry()?;
        let manifest = registry
            .manifest(id)
            .ok_or_else(|| fault(404, "plugin_not_found"))?;
        if manifest.locked {
            return Err(fault(409, "plugin_locked"));
        }
        if plugin_in_development(manifest) && enabled {
            return Err(fault(409, "plugin_in_development"));
        }
        if manifest.readiness.as_deref() == Some("acp_executor") && enabled && !acp_configured {
            return Err(fault(409, "acp_not_configured"));
        }
        if enabled && !manifest.contributions.storage_domains.is_empty() {
            self.database().sync_plugin_domains(
                id,
                &manifest.contributions.storage_domains,
                now(),
            )?;
        }
        self.database()
            .set_builtin_plugin_enabled(id, enabled, now())?;
        if id == "ant3-mcp" {
            crate::worker_runtime::warm_mcp_connections(self)?;
        }
        Ok(())
    }

    pub fn plugin_settings_view(&self, plugin_id: &str) -> PResult<Value> {
        let registry = builtin_registry()?;
        let manifest = registry
            .manifest(plugin_id)
            .ok_or_else(|| fault(404, "plugin_not_found"))?;
        let mut sections = Vec::new();
        for section in &manifest.contributions.settings {
            let stored =
                self.database()
                    .plugin_config_values(plugin_id, &section.id, "device", "")?;
            let stored = stored
                .as_ref()
                .and_then(Value::as_object)
                .cloned()
                .unwrap_or_default();
            let fields = section
                .fields
                .iter()
                .map(|field| {
                    let secret = field.kind == SettingsFieldKind::Secret;
                    let saved = stored.get(&field.key);
                    let value = if secret {
                        Value::Null
                    } else {
                        saved
                            .cloned()
                            .or_else(|| field.default.clone())
                            .unwrap_or(Value::Null)
                    };
                    let has_value = if secret {
                        saved
                            .and_then(Value::as_str)
                            .is_some_and(|value| !value.is_empty())
                    } else {
                        saved.is_some()
                    };
                    json!({
                        "key": field.key,
                        "type": field.kind,
                        "title": if field.title.trim().is_empty() { field.key.as_str() } else { field.title.as_str() },
                        "description": field.description,
                        "required": field.required,
                        "secret": secret,
                        "default": field.default,
                        "options": field.options,
                        "minimum": field.minimum,
                        "maximum": field.maximum,
                        "value": value,
                        "has_value": has_value,
                    })
                })
                .collect::<Vec<_>>();
            sections.push(json!({
                "id": section.id,
                "title": section.title,
                "description": section.description,
                "scope": section.scope,
                "fields": fields,
            }));
        }
        Ok(json!({
            "plugin_id": plugin_id,
            "sections": sections,
        }))
    }

    pub fn save_plugin_settings(
        &self,
        plugin_id: &str,
        section_id: &str,
        input: Value,
    ) -> PResult<Value> {
        let registry = builtin_registry()?;
        let manifest = registry
            .manifest(plugin_id)
            .ok_or_else(|| fault(404, "plugin_not_found"))?;
        let section = manifest
            .contributions
            .settings
            .iter()
            .find(|section| section.id == section_id)
            .ok_or_else(|| fault(404, "plugin_setting_section_not_found"))?;
        if section.scope != SettingsScope::Device {
            return Err(fault(409, "plugin_setting_scope_unsupported"));
        }
        let input = input
            .as_object()
            .ok_or_else(|| fault(400, "plugin_setting_invalid"))?;
        let existing = self
            .database()
            .plugin_config_values(plugin_id, section_id, "device", "")?
            .and_then(|value| value.as_object().cloned())
            .unwrap_or_default();
        let mut merged = existing;
        for (key, value) in input {
            let field = section
                .fields
                .iter()
                .find(|field| field.key == *key)
                .ok_or_else(|| fault(400, "plugin_setting_unknown_field"))?;
            if field.kind == SettingsFieldKind::Secret {
                if value.is_null() {
                    merged.remove(key);
                    continue;
                }
                if value.as_str().is_none_or(str::is_empty) {
                    continue;
                }
            }
            ant3_plugin_host::validate_setting_value(field, value)
                .map_err(|_| fault(400, "plugin_setting_value_invalid"))?;
            merged.insert(key.clone(), value.clone());
        }
        for field in &section.fields {
            if field.required && field.default.is_none() {
                let present = merged
                    .get(&field.key)
                    .is_some_and(|value| !value.is_null() && value.as_str() != Some(""));
                if !present {
                    return Err(fault(400, "plugin_setting_required"));
                }
            }
        }
        let changed: Vec<String> = input.keys().cloned().collect();
        self.database().save_plugin_config_values(
            plugin_id,
            section_id,
            "device",
            "",
            &Value::Object(merged),
            now(),
        )?;
        self.record(
            "plugin.settings_changed",
            plugin_id,
            json!({"section":section_id,"keys":changed}),
        )?;
        self.plugin_settings_view(plugin_id)
    }

    pub fn plugin_setting_value(
        &self,
        plugin_id: &str,
        section_id: &str,
        key: &str,
    ) -> PResult<Option<Value>> {
        let stored = self
            .database()
            .plugin_config_values(plugin_id, section_id, "device", "")?;
        if let Some(value) = stored
            .as_ref()
            .and_then(Value::as_object)
            .and_then(|object| object.get(key))
        {
            return Ok(Some(value.clone()));
        }
        let registry = builtin_registry()?;
        Ok(registry
            .settings_section(plugin_id, section_id)
            .and_then(|section| section.fields.iter().find(|field| field.key == key))
            .and_then(|field| field.default.clone()))
    }

    pub fn plugin_setting_i64(
        &self,
        plugin_id: &str,
        section_id: &str,
        key: &str,
    ) -> PResult<Option<i64>> {
        Ok(self
            .plugin_setting_value(plugin_id, section_id, key)?
            .and_then(|value| {
                value
                    .as_i64()
                    .or_else(|| value.as_f64().map(|number| number as i64))
            }))
    }

    pub fn mcp_connections_for_execution(&self) -> PResult<Vec<McpConnectionRecord>> {
        if !self.plugin_enabled("ant3-mcp")? {
            return Ok(Vec::new());
        }
        Ok(self
            .database()
            .mcp_connections()?
            .into_iter()
            .filter(|connection| connection.enabled)
            .collect())
    }

    pub fn mcp_connections_view(&self) -> PResult<Vec<Value>> {
        Ok(self
            .database()
            .mcp_connections()?
            .iter()
            .map(mcp_connection_view)
            .collect())
    }

    pub fn create_mcp_connection(&self, input: &McpConnectionInput) -> PResult<Value> {
        let transport = mcp_transport_from_input(input)?;
        let name = mcp_connection_name(&input.name)?;
        let id = self.unique_mcp_connection_id(input.id.as_deref(), &name)?;
        let record = self.database().save_mcp_connection(
            &McpConnectionWrite {
                id: &id,
                name: &name,
                transport: &transport,
                enabled: input.enabled.unwrap_or(true),
            },
            now(),
        )?;
        crate::worker_runtime::warm_mcp_connections(self)?;
        Ok(mcp_connection_view(&record))
    }

    pub fn update_mcp_connection(&self, id: &str, input: &McpConnectionInput) -> PResult<Value> {
        if self.database().mcp_connection(id)?.is_none() {
            return Err(fault(404, "mcp_connection_not_found"));
        }
        let transport = mcp_transport_from_input(input)?;
        let name = mcp_connection_name(&input.name)?;
        let existing_enabled = self
            .database()
            .mcp_connection(id)?
            .map(|record| record.enabled)
            .unwrap_or(true);
        let record = self.database().save_mcp_connection(
            &McpConnectionWrite {
                id,
                name: &name,
                transport: &transport,
                enabled: input.enabled.unwrap_or(existing_enabled),
            },
            now(),
        )?;
        crate::worker_runtime::warm_mcp_connections(self)?;
        Ok(mcp_connection_view(&record))
    }

    pub fn delete_mcp_connection(&self, id: &str) -> PResult<Value> {
        if !self.database().delete_mcp_connection(id)? {
            return Err(fault(404, "mcp_connection_not_found"));
        }
        crate::worker_runtime::warm_mcp_connections(self)?;
        Ok(json!({"deleted":true,"id":id}))
    }

    pub async fn test_mcp_connection_input(&self, input: &McpConnectionInput) -> PResult<Value> {
        let transport = mcp_transport_from_input(input)?;
        let name = mcp_connection_name(&input.name)?;
        let id = input
            .id
            .as_deref()
            .map(str::trim)
            .filter(|id| valid_name(id))
            .unwrap_or("draft")
            .to_owned();
        let record = McpConnectionRecord {
            id,
            name,
            transport,
            enabled: true,
            created_at: 0,
            updated_at: 0,
        };
        crate::worker_runtime::probe_mcp_connection(&record).await
    }

    pub async fn test_saved_mcp_connection(&self, id: &str) -> PResult<Value> {
        let record = self
            .database()
            .mcp_connection(id)?
            .ok_or_else(|| fault(404, "mcp_connection_not_found"))?;
        crate::worker_runtime::probe_mcp_connection(&record).await
    }

    fn unique_mcp_connection_id(&self, requested: Option<&str>, name: &str) -> PResult<String> {
        if let Some(requested) = requested.map(str::trim).filter(|id| !id.is_empty()) {
            validate_mcp_connection_id(requested)?;
            if self.database().mcp_connection(requested)?.is_some() {
                return Err(fault(409, "mcp_connection_exists"));
            }
            return Ok(requested.to_owned());
        }
        let base = mcp_id_slug(name);
        for index in 1..1000 {
            let suffix = if index == 1 {
                String::new()
            } else {
                format!("-{index}")
            };
            let max = 48usize.saturating_sub(suffix.len());
            let prefix: String = base.chars().take(max).collect();
            let candidate = format!("{prefix}{suffix}");
            if self.database().mcp_connection(&candidate)?.is_none() {
                validate_mcp_connection_id(&candidate)?;
                return Ok(candidate);
            }
        }
        Err(fault(409, "mcp_connection_exists"))
    }
}

fn mcp_connection_view(record: &McpConnectionRecord) -> Value {
    let mut value = json!({
        "id": record.id,
        "name": record.name,
        "transport": record.transport.kind(),
        "enabled": record.enabled,
        "configured": true,
        "created_at": record.created_at,
        "updated_at": record.updated_at,
    });
    match &record.transport {
        McpTransport::Http { url, bearer_token } => {
            value["url"] = json!(url);
            value["bearer_token"] = json!(bearer_token);
        }
        McpTransport::Stdio { command, args, env } => {
            value["command"] = json!(command);
            value["args"] = json!(args);
            value["env"] = json!(env);
        }
    }
    value
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct McpConnectionInput {
    #[serde(default)]
    pub id: Option<String>,
    pub name: String,
    pub transport: String,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub bearer_token: Option<String>,
    #[serde(default)]
    pub command: Option<String>,
    #[serde(default)]
    pub args: Option<Vec<String>>,
    #[serde(default)]
    pub env: Option<BTreeMap<String, String>>,
    #[serde(default)]
    pub enabled: Option<bool>,
}

fn mcp_connection_name(name: &str) -> PResult<String> {
    let name = name.trim();
    if name.is_empty() || name.len() > 80 || name.chars().any(char::is_control) {
        return Err(fault(400, "invalid_mcp_connection_name"));
    }
    Ok(name.to_owned())
}

fn validate_mcp_connection_id(id: &str) -> PResult<()> {
    let registry = builtin_registry()?;
    if !valid_name(id)
        || id.len() > 48
        || id.starts_with("ant3-")
        || id == ant3_plugin_api::environment::CONTEXT_MCP_SERVER
        || registry.manifest(id).is_some()
    {
        return Err(fault(400, "invalid_mcp_connection_id"));
    }
    Ok(())
}

fn mcp_id_slug(name: &str) -> String {
    let mut slug = String::new();
    let mut separator = false;
    for character in name.chars() {
        if character.is_ascii_alphanumeric() {
            if separator && !slug.is_empty() {
                slug.push('-');
            }
            slug.push(character.to_ascii_lowercase());
            separator = false;
        } else {
            separator = true;
        }
    }
    let slug = slug.trim_matches('-').to_owned();
    if slug.is_empty() {
        "mcp".into()
    } else if slug.starts_with("ant3-") || slug == "ant3" {
        format!("mcp-{slug}")
    } else {
        slug
    }
}

fn mcp_transport_from_input(input: &McpConnectionInput) -> PResult<McpTransport> {
    match input.transport.as_str() {
        "http" => {
            let url = input.url.as_deref().unwrap_or_default().trim();
            let parsed = reqwest::Url::parse(url).map_err(|_| fault(400, "invalid_mcp_url"))?;
            if url.len() > 2048
                || !matches!(parsed.scheme(), "http" | "https")
                || parsed.host_str().is_none()
                || !parsed.username().is_empty()
                || parsed.password().is_some()
            {
                return Err(fault(400, "invalid_mcp_url"));
            }
            let bearer_token = input
                .bearer_token
                .as_deref()
                .map(str::trim)
                .filter(|token| !token.is_empty())
                .map(|token| {
                    if token.len() > 4096 || token.chars().any(char::is_control) {
                        Err(fault(400, "invalid_mcp_bearer_token"))
                    } else {
                        Ok(token.to_owned())
                    }
                })
                .transpose()?;
            Ok(McpTransport::Http {
                url: url.to_owned(),
                bearer_token,
            })
        }
        "stdio" => {
            let command = input.command.as_deref().unwrap_or_default().trim();
            if command.is_empty() || command.len() > 4096 || command.contains('\0') {
                return Err(fault(400, "invalid_mcp_command"));
            }
            let args = input.args.clone().unwrap_or_default();
            if args.len() > 128
                || args
                    .iter()
                    .any(|arg| arg.len() > 4096 || arg.contains('\0'))
            {
                return Err(fault(400, "invalid_mcp_args"));
            }
            let env = input.env.clone().unwrap_or_default();
            if env.len() > 128
                || env.iter().any(|(key, value)| {
                    key.is_empty()
                        || key.len() > 128
                        || key.contains('=')
                        || key.contains('\0')
                        || value.len() > 8192
                        || value.contains('\0')
                })
            {
                return Err(fault(400, "invalid_mcp_env"));
            }
            Ok(McpTransport::Stdio {
                command: command.to_owned(),
                args,
                env,
            })
        }
        _ => Err(fault(400, "invalid_mcp_transport")),
    }
}
