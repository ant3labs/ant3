use ant3_plugin_api::{Capability, Plugin, PluginKind, PluginManifest, model::ModelBackend};
use std::sync::Arc;

struct ModelsPlugin {
    manifest: PluginManifest,
    backend: Arc<dyn ModelBackend>,
}
impl Plugin for ModelsPlugin {
    fn manifest(&self) -> &PluginManifest {
        &self.manifest
    }
    fn capabilities(&self) -> Vec<Capability> {
        Vec::new()
    }
    fn model_backend(&self) -> Option<Arc<dyn ModelBackend>> {
        Some(self.backend.clone())
    }
}

pub fn plugin(backend: Arc<dyn ModelBackend>) -> Arc<dyn Plugin> {
    let mut manifest = PluginManifest::new("ant3-models", "1.0.0", PluginKind::Model);
    manifest.metadata = backend.metadata();
    Arc::new(ModelsPlugin { manifest, backend })
}
