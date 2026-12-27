//! Built-in plugin catalog, activation rules, and managed MCP connections.
use crate::store::Store;
use ant3_plugin_api::identity::valid_name;
use ant3_plugin_api::provider::ProviderKind;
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

struct PluginDefinition {
    id: &'static str,
    category: &'static str,
    name: &'static str,
    version: &'static str,
    description: &'static str,
    default_enabled: bool,
    locked: bool,
    configuration: Option<&'static str>,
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

const PLUGINS: &[PluginDefinition] = &[
    PluginDefinition {
        id: "ant3-harness",
        category: "harnesses",
        name: "内置 Harness",
        version: "0.2.7",
        description: "Ant³ 原生单 Agent 执行循环，默认启用且不可由用户关闭；启用 ACP 时自动停用。",
        default_enabled: true,
        locked: true,
        configuration: None,
    },
    PluginDefinition {
        id: "ant3-acp",
        category: "harnesses",
        name: "外部智能体 · ACP",
        version: "0.1.0",
        description: "通过 ACP 接入外部智能体。只有配置好可用提供方后才能启用；启用后关闭内置 Harness。",
        default_enabled: false,
        locked: false,
        configuration: Some("acp"),
    },
    PluginDefinition {
        id: "ant3-mcp",
        category: "integrations",
        name: "外部 MCP 集成",
        version: "0.1.0",
        description: "管理外部 MCP Server 连接，把远端工具导入执行环境。",
        default_enabled: true,
        locked: false,
        configuration: Some("mcp"),
    },
    PluginDefinition {
        id: "ant3-knowledge",
        category: "knowledge",
        name: "知识检索",
        version: "1.0.0",
        description: "搜索已授权的工作区索引与工作坊知识。",
        default_enabled: true,
        locked: false,
        configuration: None,
    },
    PluginDefinition {
        id: "ant3-memory",
        category: "memory",
        name: "记忆召回",
        version: "1.0.0",
        description: "查询导入的 Agent 历史与工作坊记忆。",
        default_enabled: true,
        locked: false,
        configuration: None,
    },
    PluginDefinition {
        id: "ant3-telemetry",
        category: "observers",
        name: "OpenTelemetry 遥测",
        version: "1.0.0",
        description: "按 OpenObserve 配置上报新任务的执行 Trace。",
        default_enabled: true,
        locked: false,
        configuration: Some("telemetry"),
    },
    PluginDefinition {
        id: "ant3-skill-research",
        category: "skills",
        name: "研究技能包",
        version: "1.3.1",
        description: "内置深度研究与浏览器操作技能。",
        default_enabled: true,
        locked: false,
        configuration: None,
    },
    PluginDefinition {
        id: "ant3-skill-development",
        category: "skills",
        name: "开发技能包",
        version: "1.3.1",
        description: "内置编程开发、文件管理与质量验证技能。",
        default_enabled: true,
        locked: false,
        configuration: None,
    },
    PluginDefinition {
        id: "ant3-skill-documents",
        category: "skills",
        name: "文档技能包",
        version: "1.3.1",
        description: "内置文档制作与数据分析技能。",
        default_enabled: true,
        locked: false,
        configuration: None,
    },
    PluginDefinition {
        id: "ant3-skill-visual",
        category: "skills",
        name: "视觉技能包",
        version: "1.3.1",
        description: "内置电脑操作、视觉设计与动画制作技能。",
        default_enabled: true,
        locked: false,
        configuration: None,
    },
    PluginDefinition {
        id: "ant3-skill-collaboration",
        category: "skills",
        name: "协作技能包",
        version: "1.3.1",
        description: "内置任务协作与独立审查技能。",
        default_enabled: true,
        locked: false,
        configuration: None,
    },
    PluginDefinition {
        id: "ant3-skill-automation",
        category: "skills",
        name: "自动化技能包",
        version: "1.3.1",
        description: "内置定时任务与技能创建技能。",
        default_enabled: true,
        locked: false,
        configuration: None,
    },
    PluginDefinition {
        id: "ant3-analysis",
        category: "tools",
        name: "数据分析",
        version: "1.0.0",
        description: "数据分析与图表工具。",
        default_enabled: true,
        locked: false,
        configuration: None,
    },
    PluginDefinition {
        id: "ant3-automation",
        category: "tools",
        name: "自动化",
        version: "1.0.0",
        description: "日程与技能管理工具。",
        default_enabled: true,
        locked: false,
        configuration: None,
    },
    PluginDefinition {
        id: "ant3-browser",
        category: "tools",
        name: "浏览器",
        version: "1.0.0",
        description: "页面打开、阅读、交互与渲染工具。",
        default_enabled: true,
        locked: false,
        configuration: None,
    },
    PluginDefinition {
        id: "ant3-computer-use",
        category: "tools",
        name: "电脑操作",
        version: "1.0.0",
        description: "macOS 桌面观察与交互工具。",
        default_enabled: true,
        locked: false,
        configuration: None,
    },
    PluginDefinition {
        id: "ant3-documents",
        category: "tools",
        name: "文档",
        version: "1.0.0",
        description: "文档提取、预览与导出工具。",
        default_enabled: true,
        locked: false,
        configuration: None,
    },
    PluginDefinition {
        id: "ant3-filesystem",
        category: "tools",
        name: "文件系统",
        version: "1.0.0",
        description: "工作区文件读写、编辑与检索工具。",
        default_enabled: true,
        locked: false,
        configuration: None,
    },
    PluginDefinition {
        id: "ant3-image",
        category: "tools",
        name: "图像",
        version: "1.0.0",
        description: "图像检查、OCR、生成与编辑工具。",
        default_enabled: true,
        locked: false,
        configuration: None,
    },
    PluginDefinition {
        id: "ant3-media",
        category: "tools",
        name: "媒体",
        version: "1.0.0",
        description: "媒体检查与转码工具。",
        default_enabled: true,
        locked: false,
        configuration: None,
    },
    PluginDefinition {
        id: "ant3-search",
        category: "tools",
        name: "网页检索",
        version: "1.0.0",
        description: "联网搜索、来源目录与网页读取工具。",
        default_enabled: true,
        locked: false,
        configuration: None,
    },
    PluginDefinition {
        id: "ant3-session",
        category: "tools",
        name: "会话交互",
        version: "1.0.0",
        description: "执行计划、用户询问与等待工具。",
        default_enabled: true,
        locked: false,
        configuration: None,
    },
    PluginDefinition {
        id: "ant3-shell",
        category: "tools",
        name: "终端",
        version: "1.0.0",
        description: "命令执行、后台进程与输入输出工具。",
        default_enabled: true,
        locked: false,
        configuration: None,
    },
    PluginDefinition {
        id: "ant3-workspace",
        category: "tools",
        name: "工作区",
        version: "1.0.0",
        description: "工作区文件、产物与临时交付工具。",
        default_enabled: true,
        locked: false,
        configuration: None,
    },
];

pub fn builtin_plugin_ids() -> impl Iterator<Item = &'static str> {
    PLUGINS.iter().map(|plugin| plugin.id)
}

fn definition(id: &str) -> Option<&'static PluginDefinition> {
    PLUGINS.iter().find(|plugin| plugin.id == id)
}

fn providers_for(id: &str) -> Vec<ProviderKind> {
    match id {
        "ant3-automation" => vec![ProviderKind::Automation],
        "ant3-memory" => vec![ProviderKind::Memory],
        "ant3-knowledge" => vec![ProviderKind::Knowledge],
        "ant3-telemetry" => vec![ProviderKind::Observer],
        "ant3-mcp" => vec![ProviderKind::Integration],
        _ => Vec::new(),
    }
}

fn entry_points_for(id: &str) -> &'static [&'static str] {
    match id {
        "ant3-harness" => &["harness.backend", "prompt", "skills"],
        "ant3-acp" => &["harness.backend", "acp.client", "acp.config"],
        "ant3-mcp" => &["tools.external", "tools.acp.mcp", "http.config", "cli.mcp"],
        "ant3-knowledge" => &[
            "tools",
            "prompt.recall",
            "background.harvest",
            "http.search",
            "http.knowledge",
        ],
        "ant3-memory" => &[
            "tools",
            "prompt.recall",
            "prompt.owner",
            "background.learning",
            "http.memory",
        ],
        "ant3-telemetry" => &["background.observer", "http.config"],
        "ant3-automation" => &["tools", "background.scheduler", "http.message_shortcut"],
        _ if id.starts_with("ant3-skill-") => &["skills.bundle"],
        _ => &["tools"],
    }
}

fn configuration_schema_for(id: &str) -> Value {
    match id {
        "ant3-acp" => json!({
            "page": "acp",
            "type": "object",
            "description": "ACP 提供方列表与默认模型由设备本地 ACP 配置管理。",
        }),
        "ant3-mcp" => json!({
            "page": "mcp",
            "type": "object",
            "properties": {
                "connections": {"type": "array", "description": "受管外部 MCP 连接列表。"}
            },
        }),
        "ant3-telemetry" => json!({
            "page": "telemetry",
            "type": "object",
            "properties": {
                "enabled": {"type": "boolean"},
                "endpoints": {"type": "array", "items": {"type": "string"}},
                "ca_pem": {"type": "string"},
                "ingest_key": {"type": "string"}
            },
        }),
        _ => Value::Null,
    }
}

pub fn acp_executor_ids_from_preferences(store: &Store) -> PResult<Vec<String>> {
    let Some(saved) = store.database().desktop_preference("acp_providers")? else {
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

impl Store {
    pub fn builtin_plugin_states(&self) -> PResult<BTreeMap<String, bool>> {
        let stored = self.database().builtin_plugin_states()?;
        let acp_enabled = stored.get("ant3-acp").copied().unwrap_or(false);
        let mut states = BTreeMap::new();
        for plugin in PLUGINS {
            let enabled = match plugin.id {
                "ant3-harness" => !acp_enabled,
                "ant3-acp" => acp_enabled,
                _ => stored
                    .get(plugin.id)
                    .copied()
                    .unwrap_or(plugin.default_enabled),
            };
            states.insert(plugin.id.to_owned(), enabled);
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

    pub fn plugin_catalog(&self, acp_executors: &[String]) -> PResult<Value> {
        let states = self.builtin_plugin_states()?;
        let acp_configured = !acp_executors.is_empty();
        let plugins = PLUGINS
            .iter()
            .map(|plugin| {
                let enabled = states
                    .get(plugin.id)
                    .copied()
                    .unwrap_or(plugin.default_enabled);
                let configured = if plugin.id == "ant3-acp" {
                    acp_configured
                } else {
                    true
                };
                let status = if enabled {
                    "active"
                } else if plugin.id == "ant3-acp" && !acp_configured {
                    "needs_configuration"
                } else {
                    "disabled"
                };
                json!({
                    "id": plugin.id,
                    "category": plugin.category,
                    "name": plugin.name,
                    "version": plugin.version,
                    "description": plugin.description,
                    "enabled": enabled,
                    "default_enabled": plugin.default_enabled,
                    "toggleable": !plugin.locked,
                    "locked": plugin.locked,
                    "requires_configuration": plugin.id == "ant3-acp",
                    "configured": configured,
                    "configuration": plugin.configuration,
                    "configuration_schema": configuration_schema_for(plugin.id),
                    "providers": providers_for(plugin.id),
                    "entry_points": entry_points_for(plugin.id),
                    "status": status,
                })
            })
            .collect::<Vec<_>>();
        let categories = CATEGORIES
            .iter()
            .map(|category| {
                json!({
                    "id": category.id,
                    "title": category.title,
                    "description": category.description,
                })
            })
            .collect::<Vec<_>>();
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
        let plugin = definition(id).ok_or_else(|| fault(404, "plugin_not_found"))?;
        if plugin.locked {
            return Err(fault(409, "harness_plugin_locked"));
        }
        if id == "ant3-acp" && enabled && !acp_configured {
            return Err(fault(409, "acp_not_configured"));
        }
        self.database()
            .set_builtin_plugin_enabled(id, enabled, now())?;
        Ok(())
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
        Ok(mcp_connection_view(&record))
    }

    pub fn delete_mcp_connection(&self, id: &str) -> PResult<Value> {
        if !self.database().delete_mcp_connection(id)? {
            return Err(fault(404, "mcp_connection_not_found"));
        }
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
    if !valid_name(id)
        || id.len() > 48
        || id.starts_with("ant3-")
        || id == ant3_plugin_api::environment::CONTEXT_MCP_SERVER
        || builtin_plugin_ids().any(|builtin| builtin == id)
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
