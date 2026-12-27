//! Managed external MCP Client connections for native and ACP runs.
use crate::Host;
use ant3_mcp::external::{
    ExternalMcpDiscovery, ExternalMcpPlugin, ExternalMcpTransport, discover_tools,
};
use ant3_plugin_api::{CancellationToken, Plugin, PluginKind, PluginManifest};
use ant3_storage::error::{PResult, fault};
use ant3_storage::repositories::mcp_connections::{McpConnectionRecord, McpTransport};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

const DISCOVERY_TTL: Duration = Duration::from_secs(300);
const FAILURE_BACKOFF: Duration = Duration::from_secs(10);
const PLAIN_RUN_GRACE: Duration = Duration::from_millis(250);
const REQUIRED_WAIT_LIMIT: Duration = Duration::from_secs(31);
const WAIT_POLL: Duration = Duration::from_millis(25);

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

fn fingerprint(connection: &McpConnectionRecord) -> String {
    let transport = match &connection.transport {
        McpTransport::Http { url, bearer_token } => json!({
            "transport": "http",
            "url": url,
            "bearer_token": bearer_token,
        }),
        McpTransport::Stdio { command, args, env } => json!({
            "transport": "stdio",
            "command": command,
            "args": args,
            "env": env,
        }),
    };
    let identity = json!({
        "id": connection.id,
        "name": connection.name,
        "enabled": connection.enabled,
        "created_at": connection.created_at,
        "updated_at": connection.updated_at,
        "transport": transport,
    });
    let digest = Sha256::digest(identity.to_string().as_bytes());
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

struct CatalogEntry {
    fingerprint: String,
    discovery: Option<Arc<ExternalMcpDiscovery>>,
    error: Option<String>,
    pending: bool,
    refreshed_at: Option<Instant>,
    attempted_at: Option<Instant>,
}

#[derive(Clone)]
enum CatalogView {
    Ready(Arc<ExternalMcpDiscovery>),
    Pending,
    Failed(String),
    Missing,
}

/// Per-daemon cache of discovered MCP tool metadata. Live sessions and
/// credentials stay scoped to each Run; entries are keyed by a credential-
/// and-config fingerprint so updates never reuse old tools.
#[derive(Default)]
pub struct McpCatalog {
    entries: Mutex<BTreeMap<String, CatalogEntry>>,
}

impl McpCatalog {
    fn lock(&self) -> MutexGuard<'_, BTreeMap<String, CatalogEntry>> {
        self.entries.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn retain(&self, ids: &BTreeSet<String>) {
        self.lock().retain(|id, _| ids.contains(id));
    }

    fn view(&self, connection: &McpConnectionRecord, fingerprint: &str) -> CatalogView {
        let mut entries = self.lock();
        let Some(entry) = entries.get(&connection.id) else {
            return CatalogView::Missing;
        };
        if entry.fingerprint != fingerprint {
            entries.remove(&connection.id);
            return CatalogView::Missing;
        }
        if let Some(discovery) = &entry.discovery {
            CatalogView::Ready(discovery.clone())
        } else if entry.pending {
            CatalogView::Pending
        } else if let Some(error) = &entry.error {
            CatalogView::Failed(error.clone())
        } else {
            CatalogView::Missing
        }
    }

    fn pending_for(&self, connection: &McpConnectionRecord, fingerprint: &str) -> bool {
        self.lock()
            .get(&connection.id)
            .is_some_and(|entry| entry.fingerprint == fingerprint && entry.pending)
    }

    fn finish(&self, id: &str, fingerprint: &str, result: Result<ExternalMcpDiscovery, String>) {
        let mut entries = self.lock();
        if let Some(entry) = entries.get_mut(id)
            && entry.fingerprint == fingerprint
        {
            entry.pending = false;
            entry.attempted_at = Some(Instant::now());
            match result {
                Ok(discovery) => {
                    entry.discovery = Some(Arc::new(discovery));
                    entry.refreshed_at = Some(Instant::now());
                    entry.error = None;
                }
                Err(error) => {
                    // Keep a prior discovery for the same configuration so
                    // authorization still sees its tools and a live call
                    // reports the connection error instead of hiding it.
                    entry.error = Some(error);
                }
            }
        }
    }
}

/// Schedule a non-blocking discovery refresh when the cached entry is missing,
/// stale, or failed. Never blocks the caller.
fn schedule_refresh(catalog: &Arc<McpCatalog>, connection: &McpConnectionRecord) {
    let Ok(runtime) = tokio::runtime::Handle::try_current() else {
        return;
    };
    let fingerprint = fingerprint(connection);
    let now = Instant::now();
    {
        let mut entries = catalog.lock();
        let mut reset = true;
        if let Some(entry) = entries.get_mut(&connection.id)
            && entry.fingerprint == fingerprint
        {
            reset = false;
            if entry.pending {
                return;
            }
            let fresh = entry.discovery.is_some()
                && entry
                    .refreshed_at
                    .is_some_and(|at| now.saturating_duration_since(at) < DISCOVERY_TTL);
            let failed_recently = entry.error.is_some()
                && entry
                    .attempted_at
                    .is_some_and(|at| now.saturating_duration_since(at) < FAILURE_BACKOFF);
            if fresh || failed_recently {
                return;
            }
            entry.pending = true;
        }
        if reset {
            entries.insert(
                connection.id.clone(),
                CatalogEntry {
                    fingerprint: fingerprint.clone(),
                    discovery: None,
                    error: None,
                    pending: true,
                    refreshed_at: None,
                    attempted_at: None,
                },
            );
        }
    }
    let catalog = catalog.clone();
    let id = connection.id.clone();
    let transport = transport(&connection.transport);
    runtime.spawn(async move {
        let result = discover_tools(&id, transport)
            .await
            .map_err(|error| error.to_string());
        catalog.finish(&id, &fingerprint, result);
    });
}

/// Retain only the currently enabled connections and refresh missing or stale
/// catalog entries in the background.
fn warm_mcp_catalog(catalog: &Arc<McpCatalog>, connections: &[McpConnectionRecord]) {
    let ids: BTreeSet<String> = connections.iter().map(|c| c.id.clone()).collect();
    catalog.retain(&ids);
    for connection in connections {
        schedule_refresh(catalog, connection);
    }
}

pub fn warm_managed_mcp_connections(store: &Host) -> PResult<()> {
    let connections = store.enabled_mcp_connections()?;
    warm_mcp_catalog(&store.mcp_catalog(), &connections);
    Ok(())
}

pub async fn probe_mcp_connection(connection: &McpConnectionRecord) -> PResult<Value> {
    Ok(
        match ExternalMcpPlugin::connect(manifest(connection), transport(&connection.transport))
            .await
        {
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
                "error": error.to_string(),
            }),
        },
    )
}

fn required_owners(
    connections: &[McpConnectionRecord],
    required: &[String],
) -> BTreeMap<String, Vec<String>> {
    let mut owners: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for name in required {
        let owner = connections
            .iter()
            .filter(|connection| name.starts_with(&format!("mcp.{}.", connection.id)))
            .max_by_key(|connection| connection.id.len());
        if let Some(connection) = owner {
            owners
                .entry(connection.id.clone())
                .or_default()
                .push(name.clone());
        }
    }
    owners
}

fn mcp_error_code(error: &str) -> &str {
    error
        .split(": ")
        .next()
        .filter(|code| !code.is_empty())
        .unwrap_or("external_mcp_unavailable")
}

async fn wait_step(cancel: &CancellationToken, remaining: Duration) -> PResult<()> {
    tokio::select! {
        _ = cancel.cancelled() => Err(fault(409, "cancelled")),
        _ = tokio::time::sleep(remaining.min(WAIT_POLL)) => Ok(()),
    }
}

async fn wait_for_required_mcp(
    store: &Host,
    run: &str,
    catalog: &Arc<McpCatalog>,
    connections: &[McpConnectionRecord],
    needed: &BTreeMap<String, Vec<String>>,
    cancel: &CancellationToken,
) -> PResult<()> {
    let deadline = Instant::now() + REQUIRED_WAIT_LIMIT;
    loop {
        if cancel.is_cancelled() {
            return Err(fault(409, "cancelled"));
        }
        let mut pending = false;
        let mut failure: Option<(String, String)> = None;
        for connection in connections
            .iter()
            .filter(|connection| needed.contains_key(&connection.id))
        {
            let names = &needed[&connection.id];
            let fingerprint = fingerprint(connection);
            let status = catalog.view(connection, &fingerprint);
            let missing = match &status {
                CatalogView::Ready(discovery) => names.iter().any(|name| {
                    !discovery
                        .tools
                        .iter()
                        .any(|tool| tool.exposed_name == *name)
                }),
                _ => true,
            };
            if !missing {
                continue;
            }
            match status {
                CatalogView::Failed(error) => {
                    failure = Some((connection.id.clone(), error));
                    break;
                }
                CatalogView::Pending | CatalogView::Missing => {
                    schedule_refresh(catalog, connection);
                    pending = true;
                }
                CatalogView::Ready(_) => {
                    if catalog.pending_for(connection, &fingerprint) {
                        pending = true;
                    }
                }
            }
        }
        if let Some((id, error)) = failure {
            store.record(
                "execution.mcp_unavailable",
                run,
                json!({"connection": id, "error": error}),
            )?;
            return Err(fault(503, mcp_error_code(&error)));
        }
        if !pending {
            return Ok(());
        }
        if Instant::now() >= deadline {
            let id = needed.keys().next().cloned().unwrap_or_default();
            store.record(
                "execution.mcp_unavailable",
                run,
                json!({"connection": id, "error": "external_mcp_discovery_timeout"}),
            )?;
            return Err(fault(503, "external_mcp_discovery_timeout"));
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        wait_step(cancel, remaining).await?;
    }
}

/// Assemble MCP plugins for a native Run from the background catalog. Ordinary
/// Runs never wait for slow discovery; explicit MCP dependencies wait with a
/// bounded, cancellable timeout and keep the real discovery error.
pub async fn assemble_managed_mcp_plugins(
    store: &Host,
    run: &str,
    cancel: &CancellationToken,
    required: &[String],
) -> PResult<Vec<Arc<dyn Plugin>>> {
    let connections = store.enabled_mcp_connections()?;
    let catalog = store.mcp_catalog();
    let ids: BTreeSet<String> = connections.iter().map(|c| c.id.clone()).collect();
    catalog.retain(&ids);
    if connections.is_empty() {
        return Ok(Vec::new());
    }
    for connection in &connections {
        schedule_refresh(&catalog, connection);
    }
    let needed = required_owners(&connections, required);
    if needed.is_empty()
        && connections.iter().any(|connection| {
            matches!(
                catalog.view(connection, &fingerprint(connection)),
                CatalogView::Pending | CatalogView::Missing
            )
        })
    {
        // Give already-started prewarm discoveries a brief chance to finish so
        // a healthy connection is usable on the first Run, without waiting for
        // slow or offline connections.
        let deadline = Instant::now() + PLAIN_RUN_GRACE;
        loop {
            if cancel.is_cancelled() {
                return Err(fault(409, "cancelled"));
            }
            let waiting = connections.iter().any(|connection| {
                matches!(
                    catalog.view(connection, &fingerprint(connection)),
                    CatalogView::Pending | CatalogView::Missing
                )
            });
            if !waiting || Instant::now() >= deadline {
                break;
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            wait_step(cancel, remaining).await?;
        }
    }
    if !needed.is_empty() {
        wait_for_required_mcp(store, run, &catalog, &connections, &needed, cancel).await?;
    }
    let mut plugins = Vec::new();
    for connection in &connections {
        match catalog.view(connection, &fingerprint(connection)) {
            CatalogView::Ready(discovery) => {
                match ExternalMcpPlugin::from_discovery(
                    manifest(connection),
                    transport(&connection.transport),
                    (*discovery).clone(),
                ) {
                    Ok(plugin) => plugins.push(Arc::new(plugin) as Arc<dyn Plugin>),
                    Err(error) => {
                        store.record(
                            "execution.mcp_unavailable",
                            run,
                            json!({"connection": connection.id, "error": error.to_string()}),
                        )?;
                    }
                }
            }
            CatalogView::Failed(error) => {
                store.record(
                    "execution.mcp_unavailable",
                    run,
                    json!({"connection": connection.id, "error": error}),
                )?;
            }
            CatalogView::Pending | CatalogView::Missing => {}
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
