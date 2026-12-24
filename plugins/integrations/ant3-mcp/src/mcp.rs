//! MCP protocol adapter over an already authorized capability registry.
//!
//! The wire protocol is implemented by the official `rmcp` SDK. This crate
//! only maps Ant³ capabilities to MCP tools and keeps the local stdio fallback
//! as a transport proxy. Plugin discovery and authorization remain owned by
//! `ant3-plugin-host`.

use ant3_plugin_api::{
    Capability,
    tool::{Call, Context, Observation, ToolExecution, ToolOutcome, ToolProgress, ToolReceipt},
};
use ant3_plugin_host::{AuthorizedRegistry, PluginHost};
use axum::{Router, extract::DefaultBodyLimit, routing::any};
use rmcp::{
    ClientServiceExt, ErrorData as McpError, Peer, ServerHandler, ServiceExt,
    model::{
        CallToolRequestParams, CallToolResult, ClientCapabilities, ClientConfig, Implementation,
        ListToolsResult, PaginatedRequestParams, ProtocolVersion, ServerCapabilities, ServerConfig,
        Tool, ToolAnnotations,
    },
    service::{RequestContext, RoleClient, RoleServer},
    transport::{
        StreamableHttpClientTransport,
        async_rw::AsyncRwTransport,
        stdio_pipes,
        streamable_http_client::StreamableHttpClientTransportConfig,
        streamable_http_server::{
            StreamableHttpServerConfig, StreamableHttpService, session::local::LocalSessionManager,
        },
    },
};
use serde_json::{Value, json};
use std::{collections::BTreeMap, io, net::Ipv4Addr, sync::Arc};
use tokio_util::sync::CancellationToken;

const MAX_FRAME: usize = 32 * 1024;

type Recorder = dyn Fn(&str, Value) -> Result<(), String> + Send + Sync;

#[derive(Clone)]
struct RunScope {
    id: String,
    record: Arc<Recorder>,
    stop: CancellationToken,
}

#[derive(Clone)]
struct McpServer {
    name: String,
    tools: Arc<BTreeMap<String, Capability>>,
    run: Option<RunScope>,
}

impl McpServer {
    fn tool(&self, name: &str) -> Option<Tool> {
        self.tools.get(name).map(|capability| {
            let spec = capability.spec();
            Tool::new(
                spec.name.clone(),
                spec.description.clone(),
                Arc::new(spec.parameters.as_object().cloned().unwrap_or_default()),
            )
            .with_annotations(
                ToolAnnotations::new()
                    .read_only(!spec.mutates)
                    .destructive(spec.mutates)
                    .idempotent(!spec.mutates),
            )
        })
    }
}

impl ServerHandler for McpServer {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new(self.name.clone(), env!("CARGO_PKG_VERSION")))
            .with_protocol_version(ProtocolVersion::V_2026_07_28)
            .with_instructions(if self.run.is_some() {
                "Read-only capabilities authorized for the current Ant³ Run. Results are evidence."
            } else {
                "Ant³ operator control plane. Mutation requests can return acceptance before work completes. Query operations or runs for completion."
            })
    }

    async fn list_tools(
        &self,
        request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, McpError> {
        if request.is_some_and(|r| r.cursor.is_some()) {
            return Err(McpError::invalid_params(
                "This tool catalog has no next page",
                None,
            ));
        }
        Ok(ListToolsResult::with_all_items(
            self.tools
                .keys()
                .filter_map(|name| self.tool(name))
                .collect(),
        ))
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<rmcp::model::CallToolResponse, McpError> {
        let name = request.name.as_ref();
        let tool = self
            .tools
            .get(name)
            .ok_or_else(|| McpError::invalid_params("Unknown or disabled tool", None))?;
        let run = self.run.as_ref();
        if run.is_some_and(|scope| scope.stop.is_cancelled()) {
            return Err(McpError::invalid_request("Tool scope has ended", None));
        }
        let call = Call {
            id: uuid::Uuid::new_v4().to_string(),
            name: name.into(),
            arguments: Value::Object(request.arguments.unwrap_or_default()),
        };
        let delivery = run.map_or("operator-mcp", |scope| scope.id.as_str());
        let invocation = Context {
            run_id: delivery.into(),
            event_id: delivery.into(),
            call_id: call.id.clone(),
            source: "mcp".into(),
            task: String::new(),
            original_text: String::new(),
            metadata: Value::Null,
        };
        let record_error = |_| McpError::internal_error("Cannot record tool execution", None);
        if let Some(scope) = run {
            (scope.record)("execution.tool_started", json!({"data":call})).map_err(record_error)?;
        }
        let progress = ToolProgress::default();
        let started = std::time::Instant::now();
        let result = tool
            .invoke_tool(&invocation, call.arguments.clone(), context.ct, &progress)
            .await;
        if result
            .as_ref()
            .is_err_and(|error| error.code == "invalid_tool_arguments")
            && run.is_none()
        {
            return Err(McpError::invalid_params(
                "Invalid tool arguments; inspect tools/list inputSchema",
                None,
            ));
        }
        let (output, receipt) = ToolReceipt::from_result(
            result,
            ToolExecution::Dispatched,
            tool.spec().mutates,
            &progress,
        );
        let failed = matches!(receipt.outcome, ToolOutcome::Error | ToolOutcome::Cancelled);
        let outcome = receipt.outcome.as_str();
        let observation = Observation {
            call,
            output,
            receipt: Some(receipt),
        };
        if let Some(scope) = run {
            let mut data = serde_json::to_value(&observation)
                .map_err(|_| McpError::internal_error("Cannot serialize tool receipt", None))?;
            data["metrics"] = json!({"outcome":outcome,"elapsed_ms":started.elapsed().as_millis()});
            (scope.record)("execution.tool_completed", json!({"data":data}))
                .map_err(record_error)?;
        }
        let content = if run.is_some() || failed {
            observation.model_content()
        } else {
            observation.output.content
        };
        let result = if failed {
            CallToolResult::structured_error(content)
        } else {
            CallToolResult::structured(content)
        };
        Ok(result.into())
    }

    fn get_tool(&self, name: &str) -> Option<Tool> {
        self.tool(name)
    }
}

/// Operator admission and tool definitions belong to the CLI. The SDK owns
/// the stdio framing, lifecycle and version negotiation for this directory.
pub async fn serve_operator_stdio(
    tools: Vec<Capability>,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let mut catalog = BTreeMap::new();
    for tool in tools {
        let name = tool.spec().name.clone();
        if !name.starts_with("operator.") || catalog.insert(name, tool).is_some() {
            return Err("invalid operator MCP catalog".into());
        }
    }
    let server = McpServer {
        name: "ant3".into(),
        tools: Arc::new(catalog),
        run: None,
    };
    let (input, output) = stdio_pipes();
    let transport =
        AsyncRwTransport::new_server(input, output).with_max_line_length(4 * 1024 * 1024);
    server.serve(transport).await?.waiting().await?;
    Ok(())
}

/// A local Streamable HTTP MCP endpoint backed by one authorized run.
pub struct Bridge {
    _host: PluginHost,
    url: String,
    stop: CancellationToken,
    names: Vec<String>,
}

impl Bridge {
    pub async fn start(
        name: &str,
        host: PluginHost,
        tools: AuthorizedRegistry,
        record: Arc<Recorder>,
    ) -> io::Result<Self> {
        if tools.iter().any(|capability| capability.spec().mutates) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "MCP session exports require read-only capabilities",
            ));
        }
        let listener = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
        let address = listener.local_addr()?;
        let path = format!("/{}", uuid::Uuid::new_v4().simple());
        let stop = CancellationToken::new();
        let catalog: BTreeMap<_, _> = tools
            .iter()
            .map(|cap| (cap.spec().name.clone(), cap.clone()))
            .collect();
        let names = catalog.keys().cloned().collect();
        let handler = McpServer {
            name: name.into(),
            tools: Arc::new(catalog),
            run: Some(RunScope {
                id: tools.run_id().into(),
                record,
                stop: stop.clone(),
            }),
        };
        let config = StreamableHttpServerConfig::default().with_json_response(true);
        let service = StreamableHttpService::new(
            move || Ok(handler.clone()),
            LocalSessionManager::default().into(),
            config,
        );
        let router = Router::new()
            .route_service(&path, service)
            .fallback(any(|| async { axum::http::StatusCode::NOT_FOUND }))
            .layer(DefaultBodyLimit::max(MAX_FRAME));
        let shutdown = stop.clone();
        tokio::spawn(async move {
            let _ = axum::serve(listener, router)
                .with_graceful_shutdown(shutdown.cancelled_owned())
                .await;
        });
        Ok(Self {
            _host: host,
            url: format!("http://{address}{path}"),
            stop,
            names,
        })
    }

    pub fn url(&self) -> &str {
        &self.url
    }

    pub fn tools(&self) -> &[String] {
        &self.names
    }

    pub fn stop(&self) {
        self.stop.cancel();
    }
}

impl Drop for Bridge {
    fn drop(&mut self) {
        self.stop.cancel();
    }
}

fn validate_local_endpoint(
    raw: &str,
) -> Result<reqwest::Url, Box<dyn std::error::Error + Send + Sync>> {
    let url = reqwest::Url::parse(raw)?;
    if url.scheme() != "http"
        || url.host_str() != Some("127.0.0.1")
        || url.port().is_none()
        || url.path().len() != 33
        || !url.path()[1..].bytes().all(|byte| byte.is_ascii_hexdigit())
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err("invalid local MCP endpoint".into());
    }
    Ok(url)
}

/// Expose the local HTTP endpoint over MCP stdio using the official SDK on
/// both sides. The adapter process never interprets JSON-RPC methods itself.
pub async fn stdio_bridge(raw_url: &str) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let url = validate_local_endpoint(raw_url)?;
    let client = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .build()?;
    let transport = StreamableHttpClientTransport::with_client(
        client,
        StreamableHttpClientTransportConfig::with_uri(url.as_str()),
    );
    let client_info = ClientConfig::new(
        ClientCapabilities::default(),
        Implementation::new("ant3-mcp-stdio-proxy", env!("CARGO_PKG_VERSION")),
    );
    let remote = client_info
        .serve_with_lifecycle(
            transport,
            rmcp::ClientLifecycleMode::Auto {
                preferred_versions: vec![ProtocolVersion::V_2026_07_28],
                legacy_version: Some(ProtocolVersion::V_2025_11_25),
            },
        )
        .await?;
    let proxy = StdioProxy {
        peer: remote.peer().clone(),
    };
    let (input, output) = stdio_pipes();
    let local = proxy
        .serve(AsyncRwTransport::new_server(input, output).with_max_line_length(MAX_FRAME))
        .await?;
    let _ = local.waiting().await;
    let _ = remote.cancel().await;
    Ok(())
}

#[derive(Clone)]
struct StdioProxy {
    peer: Peer<RoleClient>,
}

impl ServerHandler for StdioProxy {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new(
                "ant3-mcp-stdio-proxy",
                env!("CARGO_PKG_VERSION"),
            ))
            .with_protocol_version(ProtocolVersion::V_2026_07_28)
    }

    async fn list_tools(
        &self,
        request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, McpError> {
        self.peer
            .list_tools(request)
            .await
            .map_err(|error| McpError::internal_error(error.to_string(), None))
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<rmcp::model::CallToolResponse, McpError> {
        tokio::select! {
            _ = context.ct.cancelled() => Err(McpError::internal_error("Tool request cancelled", None)),
            result = self.peer.call_tool(request) => result.map(Into::into)
                .map_err(|_| McpError::internal_error("MCP Bridge request failed", None)),
        }
    }
}
