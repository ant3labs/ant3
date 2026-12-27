//! Managed external MCP Client connections for native and ACP runs.
use crate::Host;
use ant3_mcp::external::{ExternalMcpPlugin, ExternalMcpTransport};
use ant3_plugin_api::{Plugin, PluginKind, PluginManifest};
use ant3_storage::error::PResult;
use ant3_storage::repositories::mcp_connections::{McpConnectionRecord, McpTransport};
use serde_json::{Value, json};
use std::sync::Arc;

fn transport(transport: &McpTransport) -> ExternalMcpTransport {
    match transport {
        McpTransport::Http { url, bearer_token } => ExternalMcpTransport::Http {
            url: url.clone(),
            bearer_token: bearer_token.clone(),
        },
        McpTransport::Stdio { command, args, env } => ExternalMcpTransport::Stdio {
            command: command.clone(),
            args: args.clone(),
            env: env.iter().map(|(k, v)| (k.clone(), v.clone())).collect(),
        },
    }
}

fn manifest(connection: &McpConnectionRecord) -> PluginManifest {
    let mut manifest = PluginManifest::new(connection.id.clone(), "1.0.0", PluginKind::Tool);
    manifest.metadata = json!({
        "managed": "external-mcp",
        "name": connection.name,
    });
    manifest
}

async fn connect(connection: &McpConnectionRecord) -> Result<ExternalMcpPlugin, String> {
    ExternalMcpPlugin::connect(manifest(connection), transport(&connection.transport))
        .await
        .map_err(|error| error.to_string())
}

pub async fn probe_mcp_connection(connection: &McpConnectionRecord) -> PResult<Value> {
    Ok(match connect(connection).await {
        Ok(plugin) => {
            let tools = plugin
                .capabilities()
                .iter()
                .map(|capability| capability.spec().name.clone())
                .collect::<Vec<_>>();
            let protocol_version = plugin.protocol_version().to_owned();
            let _ = plugin.stop();
            json!({
                "connected": true,
                "protocol_version": protocol_version,
                "tools": tools,
            })
        }
        Err(error) => json!({
            "connected": false,
            "error": error,
        }),
    })
}

pub async fn connect_managed_mcp_plugins(store: &Host, run: &str) -> PResult<Vec<Arc<dyn Plugin>>> {
    let connections = store.enabled_mcp_connections()?;
    if connections.is_empty() {
        return Ok(Vec::new());
    }
    let mut tasks = tokio::task::JoinSet::new();
    for connection in connections {
        tasks.spawn(async move {
            let id = connection.id.clone();
            let result = connect(&connection).await;
            (id, result)
        });
    }
    let mut plugins = Vec::new();
    while let Some(result) = tasks.join_next().await {
        let Ok((id, result)) = result else {
            continue;
        };
        match result {
            Ok(plugin) => plugins.push(Arc::new(plugin) as Arc<dyn Plugin>),
            Err(error) => {
                let _ = store.record(
                    "execution.mcp_unavailable",
                    run,
                    json!({"connection": id, "error": error}),
                );
            }
        }
    }
    Ok(plugins)
}

pub fn managed_acp_servers(connections: &[McpConnectionRecord], existing: &[Value]) -> Vec<Value> {
    let mut names = existing
        .iter()
        .filter_map(|server| server["name"].as_str())
        .map(str::to_owned)
        .collect::<std::collections::BTreeSet<_>>();
    let mut servers = Vec::new();
    for connection in connections {
        if !connection.enabled || !names.insert(connection.id.clone()) {
            continue;
        }
        let server = match &connection.transport {
            McpTransport::Http { url, bearer_token } => {
                let headers = bearer_token
                    .as_ref()
                    .filter(|token| !token.is_empty())
                    .map(
                        |token| json!([{"name":"Authorization","value":format!("Bearer {token}")}]),
                    )
                    .unwrap_or_else(|| json!([]));
                json!({
                    "type": "http",
                    "name": connection.id,
                    "url": url,
                    "headers": headers,
                })
            }
            McpTransport::Stdio { command, args, env } => {
                let env = env
                    .iter()
                    .map(|(name, value)| json!({"name": name, "value": value}))
                    .collect::<Vec<_>>();
                json!({
                    "name": connection.id,
                    "command": command,
                    "args": args,
                    "env": env,
                })
            }
        };
        servers.push(server);
    }
    servers
}
