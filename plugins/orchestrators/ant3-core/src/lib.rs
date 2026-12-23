//! Ant³ colony rules, collaboration protocol and optional orchestration plugin.
pub mod algorithms;
pub mod protocol;
pub mod prompts;
pub mod scheduling;
pub mod tools;
pub mod workshop;

pub mod board;
pub mod collaboration;
pub mod energy;
pub mod limits;
pub mod messaging;
pub mod notes;
pub mod roles;
pub mod traces;
pub mod research;
use ant3_plugin_api::{
    Capability, Plugin, PluginKind, PluginManifest,
    model::ModelReply,
    orchestrator::{
        DeviceCandidate, ExecutionRequest, OrchestrationResult, Orchestrator, PresetRouter,
        RoutePlan,
        RunDisposition,
    },
};
use serde_json::Value;
use std::sync::Arc;
use tools::CoreHost;

struct CorePlugin {
    manifest: PluginManifest,
    capabilities: Vec<Capability>,
}

struct ColonyOrchestrator;
impl Orchestrator for ColonyOrchestrator {}

impl PresetRouter for ColonyOrchestrator {
    fn ordinary_tools(&self) -> Vec<Value> {
        scheduling::routing::ordinary_tools().into_iter().collect()
    }

    fn filter_catalog(&self, task: &Value, catalog: &mut Vec<Value>) {
        scheduling::routing::filter_catalog(task, catalog);
    }

    fn default_route(&self, task: &Value, available: bool) -> bool {
        scheduling::board::default_route(task, available)
    }

    fn select_device(
        &self,
        candidates: &[DeviceCandidate],
        requirements: &Value,
        key: &str,
    ) -> Option<String> {
        workshop::dispatch::select_device(candidates, requirements, key)
    }
    fn plan_preset(
        &self,
        task: &Value,
        catalog: &[Value],
        model_available: bool,
    ) -> OrchestrationResult<RoutePlan> {
        scheduling::routing::plan_preset(task, catalog, model_available)
    }

    fn resolve_preset(
        &self,
        task_id: &str,
        reply: ModelReply,
        catalog: &[Value],
    ) -> OrchestrationResult<ExecutionRequest> {
        scheduling::routing::resolve_preset(task_id, reply, catalog)
    }

    fn default_execution(
        &self,
        task_id: &str,
        name: &str,
        version: &str,
        catalog: &[Value],
        model_available: bool,
    ) -> OrchestrationResult<ExecutionRequest> {
        scheduling::routing::default_execution(task_id, name, version, catalog, model_available)
    }

    fn settle_run(&self, state: &str, report: Option<&Value>) -> RunDisposition {
        scheduling::settlement::settle_run(state, report)
    }
}

impl Plugin for CorePlugin {
    fn manifest(&self) -> &PluginManifest {
        &self.manifest
    }
    fn capabilities(&self) -> Vec<Capability> {
        self.capabilities.clone()
    }
    fn orchestrator(&self) -> Option<Arc<dyn Orchestrator>> {
        Some(Arc::new(ColonyOrchestrator))
    }
    fn preset_router(&self) -> Option<Arc<dyn PresetRouter>> {
        Some(Arc::new(ColonyOrchestrator))
    }
}

fn with_capabilities(capabilities: Vec<Capability>) -> Arc<dyn Plugin> {
    let mut manifest = PluginManifest::new("ant3-core", "1.0.0", PluginKind::Core);
    manifest.capabilities = capabilities
        .iter()
        .map(|capability| capability.spec().name.clone())
        .collect();
    Arc::new(CorePlugin {
        manifest,
        capabilities,
    })
}

pub fn plugin(host: Arc<dyn CoreHost>, memory_schema: Value) -> Arc<dyn Plugin> {
    with_capabilities(tools::capabilities(host, memory_schema))
}

/// Dispatch has no Run-scoped tool authority; it needs only the orchestrator.
pub fn orchestrator_plugin() -> Arc<dyn Plugin> {
    with_capabilities(Vec::new())
}
