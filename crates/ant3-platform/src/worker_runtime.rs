//! Control-plane owned entry points for starting execution runtimes.
//!
//! The functions only assemble existing Worker loops. Execution behavior
//! remains in `ant3-worker`, while daemon lifecycle ownership stays in Platform.

use ant3::CancellationToken;
pub use ant3::session::SessionStore;
use ant3_models::Models;
use ant3_plugin_api::runtime::WorkGate;
pub use ant3_worker::{AcpExecutors, AcpSource, Cancellations, Host};
pub use ant3_worker::{COLONY_ENVIRONMENT_MCP_FLAG, colony_environment_mcp};

use ant3::Model;
use ant3_plugin_api::lease::RunLease;
use ant3_plugin_api::transport::TransportProvider;
use ant3_plugin_host::{AuthorizedRegistry, PluginGrant, PluginHost};
use ant3_storage::error::PResult;
use ant3_storage::error::fault;
pub use ant3_worker::remote::{Assignment, Operation, Outcome, RemoteResult, RemoteTransport};
use serde_json::Value;
use std::sync::Arc;

pub fn transport_providers() -> PResult<Vec<Arc<dyn TransportProvider>>> {
    #[cfg(feature = "ssh")]
    {
        let provider =
            ant3_plugin_host::HostedTransport::new(ant3_ssh::plugin(), "device-transport")
                .map_err(|error| fault(500, &error))?;
        Ok(vec![Arc::new(provider)])
    }
    #[cfg(not(feature = "ssh"))]
    {
        Ok(Vec::new())
    }
}

pub async fn discover_model_service(
    store: &crate::store::Store,
    input: crate::store::ModelServiceInput,
) -> PResult<Vec<String>> {
    let provider = std::sync::Arc::new(store.model_service_for_probe(input)?);
    let model =
        ant3_plugin_host::HostedModel::new(ant3_models::plugin(provider), "model-discovery")
            .map_err(|error| fault(500, &error))?;
    model
        .discover_models()
        .await
        .map_err(|error| fault(error.status, &error.code))
}

pub async fn test_model_service(
    store: &crate::store::Store,
    input: crate::store::ModelServiceInput,
) -> PResult<()> {
    if input.models.is_empty() {
        return Err(fault(400, "model_required"));
    }
    let provider = std::sync::Arc::new(store.model_service_for_probe(input)?);
    let model = ant3_plugin_host::HostedModel::new(ant3_models::plugin(provider), "model-probe")
        .map_err(|error| fault(500, &error))?;
    model
        .test_connection()
        .await
        .map_err(|error| fault(error.status, &error.code))
}

pub fn workshop_tools(
    store: &crate::store::Store,
    lease: &RunLease,
) -> PResult<(PluginHost, AuthorizedRegistry)> {
    let plugin = store
        .for_execution(lease.clone())
        .core_plugin_for_run(&lease.run_id)?;
    let id = plugin.manifest().id.clone();
    let names: Vec<_> = plugin
        .manifest()
        .capabilities
        .iter()
        .filter(|name| crate::core_host::tools::remote_allowed(name))
        .collect();
    if names.is_empty() {
        return Err(fault(403, "workshop_tool_denied"));
    }
    let mut grant = PluginGrant::for_run(&lease.run_id).plugin(&id);
    for name in names {
        grant = grant.capability(name);
    }
    let mut host = PluginHost::default();
    host.register(plugin).map_err(|error| fault(500, &error))?;
    host.start(&id).map_err(|error| fault(500, &error))?;
    let tools = host.authorize(&grant).map_err(|error| fault(403, &error))?;
    Ok((host, tools))
}

pub async fn check_harness(
    workspace: Option<&std::path::Path>,
) -> Result<std::path::PathBuf, Box<dyn std::error::Error + Send + Sync>> {
    let store = crate::store::Store::memory()
        .map_err(|error| format!("could not initialize Harness storage: {}", error.1))?;
    ant3_worker::check_harness(Host::new(Arc::new(store)), workspace).await
}

pub const REMOTE_OUTPUT_BYTES: usize = ant3_worker::remote::OUTPUT_BYTES;

pub async fn recover_sessions(host: &Host) -> ant3_storage::error::PResult<()> {
    ant3_worker::recover_sessions(host).await
}

pub fn file_runtime_available() -> bool {
    ant3_worker::file_runtime_available()
}

pub fn scratch_enabled(host: &Host) -> bool {
    ant3_worker::Scratch::enabled(host)
}
pub const SCRATCH_FILE_LIMIT: usize = ant3_worker::Scratch::FILE_LIMIT;

pub fn workspace_digest(bytes: &[u8]) -> String {
    ant3_plugin_api::workspace::digest(bytes)
}

pub fn add_colony_folders(
    host: &Host,
    paths: Vec<std::path::PathBuf>,
) -> PResult<Vec<ant3_plugin_api::environment::Folder>> {
    ant3_worker::colony_index::add_colony_folders(host, paths)
}

pub fn workspace_page(host: &Host, instance: &str, path: &str, offset: usize) -> PResult<Value> {
    ant3_worker::workspaces::LocalWorkspace::new(host).workspace_page(instance, path, offset)
}

pub fn workspace_read(host: &Host, instance: &str, path: &str) -> PResult<Value> {
    ant3_worker::workspaces::LocalWorkspace::new(host).workspace_read(instance, path)
}

pub async fn execute_remote<T: RemoteTransport + ?Sized>(
    transport: &T,
    model: Arc<ant3_models::Provider>,
    assignment: Assignment,
) -> RemoteResult<()> {
    ant3_worker::remote::execute(transport, model, assignment).await
}

pub fn spawn_worker(
    host: Host,
    models: Models,
    cancellations: Cancellations,
    shutdown: CancellationToken,
    acp: impl Into<AcpSource> + Send + 'static,
    work_gate: WorkGate,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(ant3_worker::worker_loop_with_work_gate(
        host,
        models,
        cancellations,
        shutdown,
        acp,
        work_gate,
    ))
}

pub fn spawn_colony_indexer(
    host: Host,
    shutdown: CancellationToken,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(ant3_worker::colony_index::index_colony_folders(
        host, shutdown,
    ))
}

pub fn spawn_title_generator(
    host: Host,
    models: Models,
    shutdown: CancellationToken,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(ant3_worker::generate_board_titles(host, models, shutdown))
}
