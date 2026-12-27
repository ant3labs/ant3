//! MCP Client integration for importing external MCP Server tools.
//!
//! The connector negotiates the remote MCP protocol with `rmcp`, discovers
//! remote tools, and wraps them as Ant³ capabilities. The resulting plugin is
//! still subject to normal Plugin Host registration and Run authorization.
//! Resources and prompts remain remote MCP concepts and are not silently
//! converted into tools.

use ant3_plugin_api::{
    Capability, Plugin, PluginKind, PluginManifest, Result,
    identity::valid_name,
    tool::{self, Context, Error, ToolOutput, ToolRetry, ToolSpec},
};
use rmcp::{
    ClientServiceExt, Peer,
    model::{
        CallToolRequestParams, CallToolResult, ClientCapabilities, ClientConfig, Implementation,
        ProtocolVersion,
    },
    service::{RoleClient, RunningService},
    transport::{
        ConfigureCommandExt, StreamableHttpClientTransport, TokioChildProcess,
        streamable_http_client::StreamableHttpClientTransportConfig,
    },
};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::process::Command;
use tokio_util::sync::CancellationToken;

/// Transport used to reach an external MCP Server.
#[derive(Clone)]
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

/// A single discovered external MCP tool.
#[derive(Clone, Debug)]
pub struct ExternalMcpTool {
    pub exposed_name: String,
    pub remote_name: String,
    pub description: String,
    pub parameters: Value,
    pub mutates: bool,
}

/// Discovery metadata that can be cached while each Run connects lazily.
#[derive(Clone, Debug)]
pub struct ExternalMcpDiscovery {
    pub protocol_version: String,
    pub tools: Vec<ExternalMcpTool>,
}

struct ConnectedSession {
    peer: Peer<RoleClient>,
    running: RunningService<RoleClient, ClientConfig>,
}

struct ExternalSession {
    transport: ExternalMcpTransport,
    connect_lock: tokio::sync::Mutex<()>,
    connected: Mutex<Option<ConnectedSession>>,
    stop: CancellationToken,
}

const DISCOVERY_LIMIT: Duration = Duration::from_secs(30);
const CONNECT_LIMIT: Duration = Duration::from_secs(30);
const CALL_LIMIT: Duration = Duration::from_secs(60);
const MAX_TOOL_PAGES: usize = 16;
const MAX_TOOLS: usize = 256;
const MAX_CONTENT_BYTES: usize = 256 * 1024;

enum ConnectFailure {
    Cancelled,
    Stopped,
    Timeout,
    Failed(String),
}

impl ExternalSession {
    fn new(transport: ExternalMcpTransport) -> Self {
        Self {
            transport,
            connect_lock: tokio::sync::Mutex::new(()),
            connected: Mutex::new(None),
            stop: CancellationToken::new(),
        }
    }

    fn peer(&self) -> Option<Peer<RoleClient>> {
        self.connected
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .map(|session| session.peer.clone())
    }

    fn stop(&self) {
        self.stop.cancel();
        if let Some(connected) = self
            .connected
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
        {
            connected.running.cancellation_token().cancel();
        }
    }

    async fn ensure_connected(
        &self,
        cancel: &CancellationToken,
    ) -> std::result::Result<Peer<RoleClient>, ConnectFailure> {
        if let Some(peer) = self.peer() {
            return Ok(peer);
        }
        if self.stop.is_cancelled() {
            return Err(ConnectFailure::Stopped);
        }
        if cancel.is_cancelled() {
            return Err(ConnectFailure::Cancelled);
        }
        let _guard = tokio::select! {
            biased;
            _ = cancel.cancelled() => return Err(ConnectFailure::Cancelled),
            _ = self.stop.cancelled() => return Err(ConnectFailure::Stopped),
            guard = self.connect_lock.lock() => guard,
        };
        if let Some(peer) = self.peer() {
            return Ok(peer);
        }
        if self.stop.is_cancelled() {
            return Err(ConnectFailure::Stopped);
        }
        if cancel.is_cancelled() {
            return Err(ConnectFailure::Cancelled);
        }
        let connecting = connect_transport(self.transport.clone());
        tokio::pin!(connecting);
        let outcome = tokio::select! {
            biased;
            _ = cancel.cancelled() => return Err(ConnectFailure::Cancelled),
            _ = self.stop.cancelled() => return Err(ConnectFailure::Stopped),
            outcome = tokio::time::timeout(CONNECT_LIMIT, &mut connecting) => outcome,
        };
        match outcome {
            Ok(Ok(running)) => {
                if self.stop.is_cancelled() {
                    running.cancellation_token().cancel();
                    return Err(ConnectFailure::Stopped);
                }
                let peer = running.peer().clone();
                *self.connected.lock().unwrap_or_else(|e| e.into_inner()) =
                    Some(ConnectedSession {
                        peer: peer.clone(),
                        running,
                    });
                Ok(peer)
            }
            Ok(Err(error)) => Err(ConnectFailure::Failed(error)),
            Err(_) => Err(ConnectFailure::Timeout),
        }
    }

    async fn call(
        &self,
        name: &str,
        arguments: Value,
        cancel: CancellationToken,
    ) -> tool::Result<ToolOutput> {
        let arguments = arguments.as_object().cloned().ok_or_else(|| {
            Error::new("invalid_tool_arguments").before_execution(ToolRetry::CorrectArguments)
        })?;
        if cancel.is_cancelled() || self.stop.is_cancelled() {
            return Err(Error::new("cancelled").before_execution(ToolRetry::DoNotRetry));
        }
        let peer = match self.ensure_connected(&cancel).await {
            Ok(peer) => peer,
            Err(ConnectFailure::Cancelled) => {
                return Err(Error::new("cancelled").before_execution(ToolRetry::DoNotRetry));
            }
            Err(ConnectFailure::Stopped) => {
                return Err(Error::new("external_mcp_server_stopped")
                    .before_execution(ToolRetry::DoNotRetry));
            }
            Err(ConnectFailure::Timeout) => {
                return Err(Error::new("external_mcp_connect_timeout"));
            }
            Err(ConnectFailure::Failed(error)) => return Err(error_from_connect(error)),
        };
        if cancel.is_cancelled() {
            return Err(Error::new("cancelled").before_execution(ToolRetry::DoNotRetry));
        }
        if self.stop.is_cancelled() {
            return Err(
                Error::new("external_mcp_server_stopped").before_execution(ToolRetry::DoNotRetry)
            );
        }
        let request = CallToolRequestParams::new(name.to_owned()).with_arguments(arguments);
        let response = tokio::select! {
            _ = cancel.cancelled() => return Ok(unknown("cancelled")),
            _ = self.stop.cancelled() => return Ok(unknown("external_mcp_server_stopped")),
            response = tokio::time::timeout(CALL_LIMIT, peer.call_tool(request)) => response
        };
        match response {
            Ok(Ok(response)) => output_from_remote(response),
            Ok(Err(_)) => Ok(unknown("external_mcp_call_failed")),
            Err(_) => Ok(unknown("external_mcp_call_timeout")),
        }
    }
}

fn error_from_connect(error: String) -> Error {
    let mut parts = error.splitn(2, ": ");
    let code = parts
        .next()
        .filter(|code| !code.is_empty())
        .unwrap_or("external_mcp_unavailable")
        .to_owned();
    match parts.next() {
        Some(detail) => Error::new(code).explain(detail.to_owned(), Value::Null),
        None => Error::new(code),
    }
}

fn unknown(code: &str) -> ToolOutput {
    ToolOutput {
        content: serde_json::json!({"error":code,"outcome_unknown":true,
        "message":"The external server did not confirm the result. Inspect its state before repeating the call."}),
        changed: false,
    }
}

impl Drop for ExternalSession {
    fn drop(&mut self) {
        self.stop.cancel();
        if let Some(connected) = self
            .connected
            .get_mut()
            .unwrap_or_else(|e| e.into_inner())
            .take()
        {
            connected.running.cancellation_token().cancel();
        }
    }
}

/// Connect once, list the remote tools, and close the temporary session.
pub async fn discover_tools(
    server_id: &str,
    transport: ExternalMcpTransport,
) -> Result<ExternalMcpDiscovery> {
    if !valid_name(server_id) {
        return Err("invalid_external_mcp_tool_manifest".into());
    }
    let (running, tools, protocol_version) = tokio::time::timeout(DISCOVERY_LIMIT, async {
        let running = connect_transport(transport).await?;
        let info = running
            .peer()
            .peer_info()
            .ok_or("external_mcp_peer_info_missing")?;
        if info.capabilities.tools.is_none() {
            return Err("external_mcp_tools_not_supported".into());
        }
        let tools = running
            .peer()
            .list_all_tools_with_max_pages(MAX_TOOL_PAGES)
            .await
            .map_err(|_| "external_mcp_tools_list_failed".to_owned())?
            .items;
        if tools.len() > MAX_TOOLS {
            return Err("external_mcp_tools_limit".into());
        }
        let protocol_version = info.protocol_version.as_str().to_owned();
        Ok::<_, String>((running, tools, protocol_version))
    })
    .await
    .map_err(|_| "external_mcp_discovery_timeout".to_owned())??;
    let prefix = sanitize_name(server_id);
    let mut names = BTreeSet::new();
    let mut discovered = Vec::with_capacity(tools.len());
    for tool in tools {
        let remote_name = tool.name.to_string();
        let exposed_name = format!("mcp.{prefix}.{}", sanitize_name(&remote_name));
        if !valid_name(&exposed_name) {
            running.cancellation_token().cancel();
            return Err("invalid_external_mcp_tool_name".into());
        }
        if !names.insert(exposed_name.clone()) {
            running.cancellation_token().cancel();
            return Err("external_mcp_duplicate_tool_name".into());
        }
        let read_only = tool
            .annotations
            .as_ref()
            .and_then(|annotations| annotations.read_only_hint)
            .unwrap_or(false);
        let parameters = Value::Object(tool.input_schema.as_ref().clone());
        let description = tool
            .description
            .map(|description| description.into_owned())
            .unwrap_or_else(|| format!("External MCP tool {remote_name}"));
        if description.len() > 8192 || parameters.to_string().len() > 32 * 1024 {
            running.cancellation_token().cancel();
            return Err("external_mcp_tool_schema_too_large".into());
        }
        discovered.push(ExternalMcpTool {
            exposed_name,
            remote_name,
            description,
            parameters,
            mutates: !read_only,
        });
    }
    running.cancellation_token().cancel();
    drop(running);
    Ok(ExternalMcpDiscovery {
        protocol_version,
        tools: discovered,
    })
}

/// An Ant³ plugin backed by an external MCP Server.
pub struct ExternalMcpPlugin {
    manifest: PluginManifest,
    capabilities: Vec<Capability>,
    protocol_version: String,
    session: Arc<ExternalSession>,
}

impl ExternalMcpPlugin {
    /// Build a plugin from cached discovery metadata. The MCP session is
    /// established lazily when a tool is actually called.
    pub fn from_discovery(
        mut manifest: PluginManifest,
        transport: ExternalMcpTransport,
        discovery: ExternalMcpDiscovery,
    ) -> Result<Self> {
        if manifest.kind != PluginKind::Tool || !valid_name(&manifest.id) {
            return Err("invalid_external_mcp_tool_manifest".into());
        }
        let session = Arc::new(ExternalSession::new(transport));
        let capabilities = build_capabilities(&manifest.id, &discovery.tools, &session)?;
        manifest.capabilities = capabilities
            .iter()
            .map(|capability| capability.spec().name.clone())
            .collect();
        Ok(Self {
            manifest,
            capabilities,
            protocol_version: discovery.protocol_version,
            session,
        })
    }

    /// Connect to an external MCP Server, discover its tools, and build a
    /// plugin whose capabilities use the supplied manifest identity.
    pub async fn connect(
        manifest: PluginManifest,
        transport: ExternalMcpTransport,
    ) -> Result<Self> {
        if manifest.kind != PluginKind::Tool || !valid_name(&manifest.id) {
            return Err("invalid_external_mcp_tool_manifest".into());
        }
        let discovery = discover_tools(&manifest.id, transport.clone()).await?;
        Self::from_discovery(manifest, transport, discovery)
    }

    pub fn protocol_version(&self) -> &str {
        &self.protocol_version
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
        self.session.stop();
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
                .map_err(|_| "external_mcp_http_connect_failed".into())
        }
        ExternalMcpTransport::Stdio { command, args, env } => {
            let mut command = Command::new(command);
            command.args(args).envs(env);
            let command = command.configure(|command| {
                command.kill_on_drop(true);
                command.stdin(std::process::Stdio::piped());
                command.stdout(std::process::Stdio::piped());
                command.stderr(std::process::Stdio::piped());
            });
            let transport = TokioChildProcess::new(command)
                .map_err(|error| format!("external_mcp_process_spawn_failed: {error}"))?;
            client_info
                .serve_with_lifecycle(transport, lifecycle)
                .await
                .map_err(|_| "external_mcp_stdio_connect_failed".into())
        }
    }
}

fn build_capabilities(
    server_id: &str,
    tools: &[ExternalMcpTool],
    session: &Arc<ExternalSession>,
) -> Result<Vec<Capability>> {
    let prefix = format!("mcp.{}.", sanitize_name(server_id));
    let mut names = BTreeSet::new();
    let mut capabilities = Vec::with_capacity(tools.len());
    for tool in tools {
        if !tool.exposed_name.starts_with(&prefix) || !valid_name(&tool.exposed_name) {
            return Err("invalid_external_mcp_tool_name".into());
        }
        if !names.insert(tool.exposed_name.clone()) {
            return Err("external_mcp_duplicate_tool_name".into());
        }
        if tool.description.len() > 8192 || tool.parameters.to_string().len() > 32 * 1024 {
            return Err("external_mcp_tool_schema_too_large".into());
        }
        capabilities.push(Capability::from_tool(Arc::new(ExternalTool {
            spec: ToolSpec {
                name: tool.exposed_name.clone(),
                description: tool.description.clone(),
                parameters: tool.parameters.clone(),
                mutates: tool.mutates,
            },
            remote_name: tool.remote_name.clone(),
            session: session.clone(),
        })));
    }
    Ok(capabilities)
}

struct ExternalTool {
    spec: ToolSpec,
    remote_name: String,
    session: Arc<ExternalSession>,
}

#[async_trait::async_trait]
impl tool::Tool for ExternalTool {
    fn spec(&self) -> ToolSpec {
        self.spec.clone()
    }
    async fn execute(
        &self,
        _: &Context,
        arguments: Value,
        cancel: CancellationToken,
    ) -> tool::Result<ToolOutput> {
        self.session
            .call(&self.remote_name, arguments, cancel)
            .await
    }
}

fn output_from_remote(result: CallToolResult) -> tool::Result<ToolOutput> {
    let content = result
        .structured_content
        .unwrap_or_else(|| serde_json::to_value(result.content).unwrap_or(Value::Null));
    if content.to_string().len() > MAX_CONTENT_BYTES {
        return Ok(unknown("external_mcp_result_too_large"));
    }
    if result.is_error == Some(true) {
        return Ok(ToolOutput {
            content: serde_json::json!({"error":"external_mcp_tool_error","remote_result":content}),
            changed: false,
        });
    }
    // MCP annotations describe expected behavior and cannot attest to a committed change.
    Ok(ToolOutput {
        content,
        changed: false,
    })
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
