//! Control-plane owned entry points for starting execution runtimes.
//!
//! The functions only assemble existing Worker loops. Execution behavior
//! remains in `ant3-worker`, while daemon lifecycle ownership stays in Platform.

use ant3::CancellationToken;
pub use ant3::session::SessionStore;
use ant3_models::Models;
use ant3_plugin_api::runtime::WorkGate;
pub use ant3_worker::probe_mcp_connection;
pub use ant3_worker::{AcpExecutors, AcpSource, Cancellations, Host};
pub use ant3_worker::{COLONY_ENVIRONMENT_MCP_FLAG, colony_environment_mcp};

use ant3::Model;
use ant3_plugin_api::lease::RunLease;
use ant3_plugin_host::{AuthorizedRegistry, PluginGrant, PluginHost};
use ant3_storage::error::PResult;
use ant3_storage::error::fault;
pub use ant3_worker::remote::{Assignment, Operation, Outcome, RemoteResult, RemoteTransport, WORKER_PROTOCOL_VERSION};
use serde_json::Value;
use std::sync::Arc;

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

pub async fn discover_model_service_catalog(
    store: &crate::store::Store,
    input: crate::store::ModelServiceInput,
) -> PResult<Vec<ant3_models::DiscoveredModel>> {
    let provider = store.model_service_for_probe(input)?;
    provider.discover_model_catalog().await.map_err(Into::into)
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
    let task = store
        .database()
        .portable_task(&lease.run_id)?
        .ok_or_else(|| fault(403, "run_not_portable"))?;
    let context = store
        .database()
        .remote_claim_context(&lease.run_id, &task)?;
    let kind = crate::core_host::roles::AntKind::from_preset(
        context.scope["preset_name"].as_str().unwrap_or_default(),
        context.scope["preset_version"].as_str().unwrap_or_default(),
    );
    let configuration = ant3_plugin_api::execution::Configuration::from_snapshot(
        &serde_json::from_str(&context.instance_snapshot)?,
    )?;
    let permissions =
        store.workshop_permissions(kind.unwrap_or(crate::core_host::roles::AntKind::Worker))?;
    let queen = kind == Some(crate::core_host::roles::AntKind::Queen);
    let policy = crate::core_host::tools::RunTools {
        audit: false,
        board: true,
        solo: context.task["collaboration"] == false,
        queen,
        root: context.task["parent_id"].is_null(),
        phase: crate::core_host::protocol::execution::phase(
            Some(&context.task),
            false,
            context.scope["handoff"] == true,
        ),
        can_recruit: false,
    };
    let plugin = store
        .for_execution(lease.clone())
        .core_plugin_for_run(&lease.run_id)?;
    let id = plugin.manifest().id.clone();
    let names: Vec<_> = plugin
        .manifest()
        .capabilities
        .iter()
        .filter(|name| {
            !configuration.agent_only
                && crate::core_host::tools::remote_allowed(name)
                && policy.allows(name, |name| {
                    configuration.allows_tool(queen, permissions, name)
                })
        })
        .cloned()
        .collect();
    let mut host = PluginHost::default();
    let mut grant = PluginGrant::for_run(&lease.run_id);
    // An empty capability selector means all capabilities within a selected plugin.
    // Keep the grant's plugin set empty when the Run has no eligible Core tools.
    if !names.is_empty() {
        host.register(plugin).map_err(|error| fault(500, &error))?;
        host.start(&id).map_err(|error| fault(500, &error))?;
        grant = grant.plugin(id);
        for name in names {
            grant = grant.capability(name);
        }
    }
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

impl crate::store::Store {
    pub fn native_work_tool_specs(&self) -> PResult<Vec<ant3_plugin_api::tool::ToolSpec>> {
        ant3_worker::native_work_tool_specs(&Host::new(Arc::new(self.clone())))
    }

    pub(crate) fn supports_required_tools(
        &self,
        configuration: &ant3_plugin_api::execution::Configuration,
        kind: Option<crate::core_host::roles::AntKind>,
        permissions: ant3_plugin_api::permissions::ExecutionPermissions,
        required: &[String],
    ) -> PResult<bool> {
        if required.is_empty() {
            return Ok(true);
        }
        Ok(
            crate::core_host::protocol::board::required_tools_valid(required)
                && configuration.allows_required_tools(
                    kind == Some(crate::core_host::roles::AntKind::Queen),
                    permissions,
                    required,
                    &self.native_work_tool_specs()?,
                ),
        )
    }
}

pub fn workshop_temporary_workspace_publish(store: &crate::store::Store, lease: &RunLease) -> PResult<bool> {
    use crate::core_host::roles::AntKind;
    let task = store
        .database()
        .portable_task(&lease.run_id)?
        .ok_or_else(|| fault(403, "run_not_portable"))?;
    let context = store
        .database()
        .remote_claim_context(&lease.run_id, &task)?;
    let kind = AntKind::from_preset(
        context.scope["preset_name"].as_str().unwrap_or_default(),
        context.scope["preset_version"].as_str().unwrap_or_default(),
    );
    let config = ant3_plugin_api::execution::Configuration::from_snapshot(&serde_json::from_str(
        &context.instance_snapshot,
    )?)?;
    Ok(!context.required_tools.is_empty()
        && !config.agent_only
        && config.allows_tool(
            kind == Some(AntKind::Queen),
            store.workshop_permissions(kind.unwrap_or(AntKind::Worker))?,
            "workspace.temporary.publish",
        ))
}

pub fn file_runtime_available() -> bool {
    ant3_worker::file_runtime_available()
}

pub fn temporary_workspace_enabled(host: &Host) -> bool {
    ant3_worker::TemporaryWorkspace::enabled(host)
}
pub fn temporary_workspace_tools(host: &Host) -> Vec<&'static str> {
    if !temporary_workspace_enabled(host) {
        return Vec::new();
    }
    crate::core_host::protocol::board::PORTABLE_TOOLS
        .iter()
        .copied()
        .chain(std::iter::once("workspace.temporary.publish"))
        .collect()
}
pub const TEMPORARY_WORKSPACE_FILE_LIMIT: usize = ant3_worker::TemporaryWorkspace::FILE_LIMIT;

pub fn workspace_digest(bytes: &[u8]) -> String {
    ant3_plugin_api::workspace::digest(bytes)
}

pub use ant3_worker::colony_index::{DIRECTORY_HELPER_FLAG, browse_colony_folders, directory_helper};

pub async fn add_colony_folders(
    host: &Host,
    paths: Vec<std::path::PathBuf>,
    shutdown: &CancellationToken,
) -> PResult<Vec<ant3_plugin_api::environment::Folder>> {
    ant3_worker::colony_index::add_colony_folders(host, paths, shutdown).await
}

pub fn workspace_page(host: &Host, instance: &str, path: &str, offset: usize) -> PResult<Value> {
    ant3_worker::workspaces::LocalWorkspace::new(host).workspace_page(instance, path, offset)
}

pub fn workspace_read(host: &Host, instance: &str, path: &str) -> PResult<Value> {
    ant3_worker::workspaces::LocalWorkspace::new(host).workspace_read(instance, path)
}

pub fn supports_temporary_workspace(tools: &[String]) -> bool {
    let supported = crate::core_host::protocol::board::PORTABLE_TOOLS;
    tools.len() == supported.len() + 1
        && supported
            .iter()
            .all(|name| tools.iter().any(|tool| tool == name))
        && tools
            .iter()
            .any(|name| name == "workspace.temporary.publish")
}

pub async fn execute_remote<T: RemoteTransport + ?Sized>(
    transport: &T,
    model: Arc<ant3_models::Provider>,
    assignment: Assignment,
) -> RemoteResult<()> {
    ant3_worker::remote::execute(
        transport, model, assignment,
        crate::core_host::protocol::board::portable_tools,
        crate::core_host::tools::remote_allowed,
    ).await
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

pub fn spawn_title_generator(
    host: Host,
    models: Models,
    shutdown: CancellationToken,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(ant3_worker::generate_board_titles(host, models, shutdown))
}

pub fn warm_mcp_connections(store: &crate::store::Store) -> PResult<()> {
    let host = Host::new(Arc::new(store.clone()));
    ant3_worker::mcp_connections::warm_managed_mcp_connections(&host)
}
