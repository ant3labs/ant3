//! MCP protocol adapter over an already authorized capability registry.
//!
//! The wire protocol is implemented by the official `rmcp` SDK. This crate
//! only maps Ant³ capabilities to MCP tools and keeps the local stdio fallback
//! as a transport proxy. Plugin discovery and authorization remain owned by
//! `ant3-plugin-host`.

use ant3_plugin_host::{AuthorizedRegistry, PluginHost};
use axum::{Router, extract::DefaultBodyLimit, routing::any};
use rmcp::{
    ClientServiceExt, ErrorData as McpError, Peer, ServerHandler, ServiceExt,
    model::{
        CallToolRequestParams, CallToolResult, ClientCapabilities, ClientConfig, ContentBlock,
        Implementation, ListToolsResult, PaginatedRequestParams, ProtocolVersion,
        ServerCapabilities, ServerConfig, Tool, ToolAnnotations,
    },
    service::{RequestContext, RoleClient, RoleServer},
    transport::{
        StreamableHttpClientTransport, stdio,
        streamable_http_client::StreamableHttpClientTransportConfig,
        streamable_http_server::{
            StreamableHttpServerConfig, StreamableHttpService, session::local::LocalSessionManager,
        },
    },
};
use serde_json::Value;
use std::{io, net::Ipv4Addr, sync::Arc};
use tokio_util::sync::CancellationToken;

const MAX_FRAME: usize = 32 * 1024;

#[derive(Clone)]
struct McpServer {
    name: String,
    tools: AuthorizedRegistry,
}

impl McpServer {
    fn tool(&self, name: &str) -> Option<Tool> {
        self.tools.get(name).map(|capability| {
            let spec = capability.spec();
            let schema = spec.parameters.as_object().cloned().unwrap_or_default();
            Tool::new(
                spec.name.clone(),
                spec.description.clone(),
                Arc::new(schema),
            )
            .with_annotations(
                ToolAnnotations::new()
                    .read_only(!spec.mutates)
                    .destructive(spec.mutates)
                    .idempotent(!spec.mutates),
            )
        })
    }

    fn tools(&self) -> Vec<Tool> {
        self.tools
            .iter()
            .filter_map(|capability| self.tool(&capability.spec().name))
            .collect()
    }
}

impl ServerHandler for McpServer {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new(
                self.name.clone(),
                env!("CARGO_PKG_VERSION"),
            ))
            .with_protocol_version(ProtocolVersion::V_2026_07_28)
            .with_instructions(
                "Only capabilities explicitly authorized by the Ant³ host are exposed.",
            )
    }

    async fn list_tools(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, McpError> {
        Ok(ListToolsResult::with_all_items(self.tools()))
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<rmcp::model::CallToolResponse, McpError> {
        let name = request.name.as_ref();
        if self.tools.get(name).is_none() {
            return Err(McpError::method_not_found::<
                rmcp::model::CallToolRequestMethod,
            >());
        }
        let arguments = Value::Object(request.arguments.unwrap_or_default());
        match self.tools.invoke(name, arguments, context.ct).await {
            Ok(output) => Ok(CallToolResult::structured(output.content).into()),
            Err(error) => Ok(CallToolResult::error(vec![ContentBlock::text(error)]).into()),
        }
    }

    fn get_tool(&self, name: &str) -> Option<Tool> {
        self.tool(name)
    }
}

/// A local Streamable HTTP MCP endpoint backed by one authorized run.
pub struct Bridge {
    _host: PluginHost,
    url: String,
    stop: CancellationToken,
}

impl Bridge {
    pub async fn start(
        name: &str,
        host: PluginHost,
        tools: AuthorizedRegistry,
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
        let handler = McpServer {
            name: name.into(),
            tools,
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
        })
    }

    pub fn url(&self) -> &str {
        &self.url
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
    let local = proxy.serve(stdio()).await?;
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
        _context: RequestContext<RoleServer>,
    ) -> Result<rmcp::model::CallToolResponse, McpError> {
        self.peer
            .call_tool(request)
            .await
            .map(Into::into)
            .map_err(|error| McpError::internal_error(error.to_string(), None))
    }
}
