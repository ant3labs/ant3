//! Ant³ colony rules, collaboration protocol and optional orchestration plugin.
pub mod algorithms;
pub mod protocol;
pub mod tools;
pub mod workshop;

use ant3_domain::limits;
use ant3_plugin_api::{
    Capability, Plugin, PluginKind, PluginManifest,
    orchestrator::{DeviceCandidate, Orchestrator},
};
use serde_json::Value;
use std::sync::Arc;
use tools::CoreHost;

struct CorePlugin {
    manifest: PluginManifest,
    capabilities: Vec<Capability>,
}

struct ColonyOrchestrator;
impl Orchestrator for ColonyOrchestrator {
    fn select_device(
        &self,
        candidates: &[DeviceCandidate],
        requirements: &Value,
        key: &str,
    ) -> Option<String> {
        workshop::dispatch::select_device(candidates, requirements, key)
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
