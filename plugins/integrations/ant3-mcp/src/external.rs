//! MCP Client integration for importing external MCP Server tools.
//!
//! The connector negotiates the remote MCP protocol with `rmcp`, discovers
//! remote tools, and wraps them as Ant³ capabilities. The resulting plugin is
//! still subject to normal Plugin Host registration and Run authorization.
//! Resources and prompts remain remote MCP concepts and are not silently
//! converted into tools.

use ant3_plugin_api::{Capability, Output, Plugin, PluginManifest, Result, Spec};
use rmcp::{
    ClientServiceExt, Peer,
    model::{
        CallToolRequestParams, CallToolResult, ClientCapabilities, ClientConfig, Implementation,
        ProtocolVersion, Tool,
    },
    service::{RoleClient, RunningService},
    transport::{
        ConfigureCommandExt, StreamableHttpClientTransport, TokioChildProcess,
        streamable_http_client::StreamableHttpClientTransportConfig,
    },
};
use serde_json::Value;
use std::{collections::{BTreeMap, BTreeSet}, sync::{Arc, Mutex}};
use tokio::process::Command;
use tokio_util::sync::CancellationToken;

/// Transport used to reach an external MCP Server.
#[derive(Clone, Debug)]
pub enum ExternalMcpTransport {
    /// Connect to a Streamable HTTP MCP endpoint.
    Http {
        url: String,
        bearer_token: Option<String>,
    },
    /// Spawn an MCP Server and communicate over its stdio pipes.
    Stdio {
        command: String,
        args: Vec<String>,
        env: BTreeMap<String, String>,
    },
}

struct ExternalSession {
    peer: Peer<RoleClient>,
    running: Mutex<Option<RunningService<RoleClient, ClientConfig>>>,
    stop: CancellationToken,
}

impl ExternalSession {
    async fn call(
        &self,
        name: &str,
        arguments: Value,
        cancel: CancellationToken,
        mutates: bool,
    ) -> Result<Output> {
        let arguments = arguments
            .as_object()
            .cloned()
            .ok_or_else(|| "invalid_tool_arguments".to_owned())?;
        let request = CallToolRequestParams::new(name.to_owned()).with_arguments(arguments);
        let response = tokio::select! {
            _ = cancel.cancelled() => return Err("cancelled".into()),
            _ = self.stop.cancelled() => return Err("external_mcp_server_stopped".into()),
            response = self.peer.call_tool(request) => response
        }
        .map_err(|error| format!("external_mcp_call_failed: {error}"))?;
        output_from_remote(response, mutates)
    }
}

impl Drop for ExternalSession {
    fn drop(&mut self) {
        self.stop.cancel();
        let _ = self.running.get_mut().ok().and_then(Option::take);
    }
}

/// An Ant³ plugin backed by an external MCP Server.
pub struct ExternalMcpPlugin {
    manifest: PluginManifest,
    capabilities: Vec<Capability>,
    session: Arc<ExternalSession>,
}

impl ExternalMcpPlugin {
    /// Connect to an external MCP Server, discover its tools, and build a
    /// plugin whose capabilities use the supplied manifest identity.
    pub async fn connect(
        mut manifest: PluginManifest,
        transport: ExternalMcpTransport,
    ) -> Result<Self> {
        let running = connect_transport(transport).await?;
        let tools = running
            .peer()
            .list_tools(None)
            .await
            .map_err(|error| format!("external_mcp_tools_list_failed: {error}"))?
            .tools;
        let session = Arc::new(ExternalSession {
            peer: running.peer().clone(),
            running: Mutex::new(Some(running)),
            stop: CancellationToken::new(),
        });
        let capabilities = build_capabilities(&manifest.id, tools, &session)?;
        manifest.capabilities = capabilities
            .iter()
            .map(|capability| capability.spec().name.clone())
            .collect();
        Ok(Self {
            manifest,
            capabilities,
            session,
        })
    }

    pub fn remote_tool_count(&self) -> usize {
        self.capabilities.len()
    }
}

impl Plugin for ExternalMcpPlugin {
    fn manifest(&self) -> &PluginManifest {
        &self.manifest
    }

    fn capabilities(&self) -> Vec<Capability> {
        self.capabilities.clone()
    }

    fn stop(&self) -> Result<()> {
        self.session.stop.cancel();
        Ok(())
    }
}

async fn connect_transport(
    transport: ExternalMcpTransport,
) -> Result<RunningService<RoleClient, ClientConfig>> {
    let client_info = ClientConfig::new(
        ClientCapabilities::default(),
        Implementation::new("ant3-mcp-client", env!("CARGO_PKG_VERSION")),
    );
    let lifecycle = rmcp::ClientLifecycleMode::Auto {
        preferred_versions: vec![ProtocolVersion::V_2026_07_28],
        legacy_version: Some(ProtocolVersion::V_2025_11_25),
    };
    match transport {
        ExternalMcpTransport::Http { url, bearer_token } => {
            let client = reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .map_err(|error| format!("external_mcp_http_client_failed: {error}"))?;
            let mut config = StreamableHttpClientTransportConfig::with_uri(url);
            config.auth_header = bearer_token.map(|token| format!("Bearer {token}"));
            let transport = StreamableHttpClientTransport::with_client(client, config);
            client_info
                .serve_with_lifecycle(transport, lifecycle)
                .await
                .map_err(|error| format!("external_mcp_http_connect_failed: {error}"))
        }
        ExternalMcpTransport::Stdio {
            command,
            args,
            env,
        } => {
            let mut command = Command::new(command);
            command.args(args).envs(env);
            let command = command.configure(|command| {
                command.stdin(std::process::Stdio::piped());
                command.stdout(std::process::Stdio::piped());
                command.stderr(std::process::Stdio::piped());
            });
            let transport = TokioChildProcess::new(command)
                .map_err(|error| format!("external_mcp_process_spawn_failed: {error}"))?;
            client_info
                .serve_with_lifecycle(transport, lifecycle)
                .await
                .map_err(|error| format!("external_mcp_stdio_connect_failed: {error}"))
        }
    }
}

fn build_capabilities(
    server_id: &str,
    tools: Vec<Tool>,
    session: &Arc<ExternalSession>,
) -> Result<Vec<Capability>> {
    let prefix = sanitize_name(server_id);
    let mut names = BTreeSet::new();
    let mut capabilities = Vec::with_capacity(tools.len());
    for tool in tools {
        let remote_name = tool.name.to_string();
        let exposed_name = format!("mcp.{prefix}.{}", sanitize_name(&remote_name));
        if !names.insert(exposed_name.clone()) {
            return Err("external_mcp_duplicate_tool_name".into());
        }
        let read_only = tool
            .annotations
            .as_ref()
            .and_then(|annotations| annotations.read_only_hint)
            .unwrap_or(false);
        let mutates = !read_only;
        let parallel_safe = tool
            .annotations
            .as_ref()
            .and_then(|annotations| annotations.idempotent_hint)
            .unwrap_or(false);
        let session = Arc::clone(session);
        let parameters = Value::Object(tool.input_schema.as_ref().clone());
        let description = tool
            .description
            .map(|description| description.into_owned())
            .unwrap_or_else(|| format!("External MCP tool {remote_name}"));
        capabilities.push(Capability::new(
            Spec {
                name: exposed_name,
                description,
                parameters,
                mutates,
                parallel_safe,
            },
            move |arguments, cancel| {
                let session = Arc::clone(&session);
                let remote_name = remote_name.clone();
                async move { session.call(&remote_name, arguments, cancel, mutates).await }
            },
        ));
    }
    Ok(capabilities)
}

fn output_from_remote(result: CallToolResult, mutates: bool) -> Result<Output> {
    let content = result
        .structured_content
        .unwrap_or_else(|| serde_json::to_value(result.content).unwrap_or(Value::Null));
    if result.is_error == Some(true) {
        return Err(format!("external_mcp_tool_error: {content}"));
    }
    Ok(Output { content, changed: mutates })
}

fn sanitize_name(name: &str) -> String {
    let sanitized = name
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() || matches!(character, '.' | '_' | '-') {
                character
            } else {
                '_'
            }
        })
        .collect::<String>();
    if sanitized.is_empty() {
        "server".into()
    } else {
        sanitized
    }
}
