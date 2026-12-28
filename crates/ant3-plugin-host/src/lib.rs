//! Trusted in-process host for Ant³ plugins.
//!
//! The host owns admission, lifecycle state and per-run authorization. Plugin
//! code receives only the capability handler and cannot grant itself a new
//! capability or permission.

pub use ant3_plugin_api::CancellationToken;
use ant3_plugin_api::orchestrator::{Orchestrator, PresetRouter};
use ant3_plugin_api::{
    API_VERSION, Capability, Plugin, PluginKind, PluginManifest, PluginState, Result,
    model::{
        LiveOutput, ModelBackend, ModelContextLimits, ModelInput, ModelReply, ModelServiceError,
    },
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet, btree_map::Entry},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

pub use ant3_plugin_api::{Output, StaticPlugin};

mod model_budget;
pub use model_budget::{BudgetReservation, GlobalBudgetBlock, GlobalModelBudget, configure_global_model_budget, record_external_model_usage};
mod model_capacity;
pub use model_capacity::{ModelCall, admission_status, configure_model_capacity, configure_model_slots};
mod transport;
pub use transport::HostedTransport;
mod workspace_lock;
pub use workspace_lock::{WriteGuard, WriteKey};
mod contributions;
pub use contributions::{ContributionRegistry, runtime_supported, validate_setting_value};
pub mod runtime;
pub use runtime::{ContributionRuntime, RuntimeHost};
mod trigger;

/// Host-owned directory of factories for plugins whose instances need a
/// run-scoped context. The directory owns factory registration and ordering,
/// while each build receives the current context and returns a fresh plugin.
type PluginFactory<C, P> = dyn Fn(&C) -> Result<P> + Send + Sync;

pub struct PluginDirectory<C, P> {
    factories: BTreeMap<String, Arc<PluginFactory<C, P>>>,
}

impl<C, P> Default for PluginDirectory<C, P> {
    fn default() -> Self {
        Self {
            factories: BTreeMap::new(),
        }
    }
}

impl<C, P> PluginDirectory<C, P> {
    pub fn register<F>(&mut self, id: impl Into<String>, factory: F) -> Result<()>
    where
        F: Fn(&C) -> Result<P> + Send + Sync + 'static,
    {
        let id = id.into();
        validate_name(&id, "invalid_plugin_factory_id")?;
        if self.factories.insert(id, Arc::new(factory)).is_some() {
            return Err("duplicate_plugin_factory_id".into());
        }
        Ok(())
    }

    pub fn ids(&self) -> impl Iterator<Item = &str> {
        self.factories.keys().map(String::as_str)
    }

    pub fn build_all(&self, context: &C) -> Result<Vec<P>> {
        self.factories
            .values()
            .map(|factory| factory(context))
            .collect()
    }

    pub fn build(&self, id: &str, context: &C) -> Result<P> {
        self.factories
            .get(id)
            .ok_or_else(|| "plugin_factory_not_found".to_owned())?(context)
    }
}

#[derive(Clone, Default)]
pub struct CapabilityRegistry(BTreeMap<String, Capability>);

impl CapabilityRegistry {
    pub fn register(&mut self, capability: Capability) -> Result<()> {
        validate_name(&capability.spec().name, "invalid_capability_name")?;
        match self.0.entry(capability.spec().name.clone()) {
            Entry::Vacant(entry) => {
                entry.insert(capability);
                Ok(())
            }
            Entry::Occupied(_) => Err("duplicate_capability_name".into()),
        }
    }

    pub fn get(&self, name: &str) -> Option<&Capability> {
        self.0.get(name)
    }

    pub fn iter(&self) -> impl Iterator<Item = &Capability> {
        self.0.values()
    }

    pub async fn invoke(
        &self,
        name: &str,
        arguments: Value,
        cancel: CancellationToken,
    ) -> Result<Output> {
        self.get(name)
            .ok_or_else(|| "unknown_capability".to_owned())?
            .invoke(arguments, cancel)
            .await
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PluginDescriptor {
    pub id: String,
    pub version: String,
    pub api_version: String,
    pub kind: ant3_plugin_api::PluginKind,
    pub state: PluginState,
    pub capabilities: Vec<String>,
    pub permissions: Vec<String>,
}

struct LoadedPlugin {
    plugin: Arc<dyn Plugin>,
    registry: CapabilityRegistry,
    revocation: Arc<AtomicBool>,
    state: PluginState,
    last_error: Option<String>,
}

#[derive(Default)]
pub struct PluginHost {
    plugins: BTreeMap<String, LoadedPlugin>,
}

impl PluginHost {
    pub fn register(&mut self, plugin: Arc<dyn Plugin>) -> Result<()> {
        let manifest = plugin.manifest();
        validate_manifest(manifest)?;
        if manifest.api_version != API_VERSION {
            return Err("plugin_api_version_unsupported".into());
        }
        if self.plugins.contains_key(&manifest.id) {
            return Err("duplicate_plugin_id".into());
        }
        if manifest.kind == PluginKind::Model && plugin.model_backend().is_none() {
            return Err("plugin_model_manifest_mismatch".into());
        }
        if matches!(manifest.kind, PluginKind::Core | PluginKind::Orchestrator)
            && plugin.orchestrator().is_none()
        {
            return Err("plugin_orchestrator_manifest_mismatch".into());
        }
        if manifest.kind == PluginKind::Connector
            && (plugin.transport_provider().is_none() || !manifest.capabilities.is_empty())
        {
            return Err("plugin_transport_manifest_mismatch".into());
        }
        let revocation = Arc::new(AtomicBool::new(true));
        let mut registry = CapabilityRegistry::default();
        for capability in plugin.capabilities() {
            let capability = capability.with_revocation(revocation.clone());
            registry.register(capability)?;
        }
        let actual: BTreeSet<_> = registry
            .iter()
            .map(|capability| capability.spec().name.clone())
            .collect();
        let declared: BTreeSet<_> = manifest.capabilities.iter().cloned().collect();
        if actual != declared {
            return Err("plugin_capability_manifest_mismatch".into());
        }
        self.plugins.insert(
            manifest.id.clone(),
            LoadedPlugin {
                plugin,
                registry,
                revocation,
                state: PluginState::Registered,
                last_error: None,
            },
        );
        Ok(())
    }

    pub fn start_all(&mut self) -> Result<()> {
        let ids = self.plugins.keys().cloned().collect::<Vec<_>>();
        for id in ids {
            self.start(&id)?;
        }
        Ok(())
    }

    pub fn start(&mut self, id: &str) -> Result<()> {
        let plugin = self
            .plugins
            .get_mut(id)
            .ok_or_else(|| "plugin_not_found".to_owned())?;
        if matches!(plugin.state, PluginState::Ready) {
            return Ok(());
        }
        if !matches!(plugin.state, PluginState::Registered | PluginState::Stopped) {
            return Err("plugin_invalid_lifecycle_transition".into());
        }
        plugin.state = PluginState::Starting;
        plugin.revocation.store(true, Ordering::Release);
        if let Err(error) = plugin.plugin.start() {
            plugin.state = PluginState::Failed;
            plugin.revocation.store(false, Ordering::Release);
            plugin.last_error = Some(error.clone());
            return Err(error);
        }
        plugin.state = PluginState::Ready;
        plugin.last_error = None;
        Ok(())
    }

    pub fn stop_all(&mut self) -> Result<()> {
        let ids = self.plugins.keys().cloned().collect::<Vec<_>>();
        let mut first_error = None;
        for id in ids.into_iter().rev() {
            if let Err(error) = self.stop(&id) {
                first_error.get_or_insert(error);
            }
        }
        first_error.map_or(Ok(()), Err)
    }

    pub fn stop(&mut self, id: &str) -> Result<()> {
        let plugin = self
            .plugins
            .get_mut(id)
            .ok_or_else(|| "plugin_not_found".to_owned())?;
        if matches!(plugin.state, PluginState::Stopped | PluginState::Registered) {
            return Ok(());
        }
        if !matches!(plugin.state, PluginState::Ready | PluginState::Failed) {
            return Err("plugin_invalid_lifecycle_transition".into());
        }
        plugin.state = PluginState::Stopping;
        plugin.revocation.store(false, Ordering::Release);
        if let Err(error) = plugin.plugin.stop() {
            plugin.state = PluginState::Failed;
            plugin.last_error = Some(error.clone());
            return Err(error);
        }
        plugin.state = PluginState::Stopped;
        plugin.last_error = None;
        Ok(())
    }

    pub fn descriptors(&self) -> Vec<PluginDescriptor> {
        self.plugins
            .values()
            .map(|plugin| {
                let manifest = plugin.plugin.manifest();
                PluginDescriptor {
                    id: manifest.id.clone(),
                    version: manifest.version.clone(),
                    api_version: manifest.api_version.clone(),
                    kind: manifest.kind.clone(),
                    state: plugin.state.clone(),
                    capabilities: manifest.capabilities.clone(),
                    permissions: manifest.permissions.clone(),
                }
            })
            .collect()
    }

    fn authorized_plugin(&self, grant: &PluginGrant, id: &str) -> Result<&LoadedPlugin> {
        if grant.run_id.trim().is_empty() {
            return Err("invalid_plugin_run_id".into());
        }
        if !grant.plugins.contains(id) {
            return Err("plugin_permission_denied".into());
        }
        let plugin = self
            .plugins
            .get(id)
            .ok_or_else(|| "plugin_not_found".to_owned())?;
        if plugin.state != PluginState::Ready {
            return Err("plugin_not_ready".into());
        }
        if plugin
            .plugin
            .manifest()
            .permissions
            .iter()
            .any(|permission| !grant.permissions.contains(permission))
        {
            return Err("plugin_permission_denied".into());
        }
        Ok(plugin)
    }

    /// Typed model capabilities are authorized by plugin identity, independently
    /// of the JSON tool capability list.
    pub fn authorize_model(&self, grant: &PluginGrant, id: &str) -> Result<Arc<dyn ModelBackend>> {
        self.authorize_model_for(grant, id, ModelCall::default())
    }

    fn authorize_model_for(
        &self,
        grant: &PluginGrant,
        id: &str,
        call: ModelCall,
    ) -> Result<Arc<dyn ModelBackend>> {
        let plugin = self.authorized_plugin(grant, id)?;
        if !grant.capabilities.is_empty() {
            return Err("plugin_model_permission_denied".into());
        }
        plugin
            .plugin
            .model_backend()
            .map(|backend| model_capacity::ScheduledModel::wrap(backend, &grant.run_id, call))
            .ok_or_else(|| "plugin_model_backend_missing".into())
    }

    pub fn activate_model(
        &mut self,
        plugin: Arc<dyn Plugin>,
        run: &str,
    ) -> Result<Arc<dyn ModelBackend>> {
        self.activate_model_for(plugin, run, ModelCall::default())
    }

    pub fn activate_model_for(
        &mut self,
        plugin: Arc<dyn Plugin>,
        run: &str,
        call: ModelCall,
    ) -> Result<Arc<dyn ModelBackend>> {
        if run.trim().is_empty() {
            return Err("invalid_plugin_run_id".into());
        }
        let id = plugin.manifest().id.clone();
        let grant = PluginGrant::for_run(run).plugin(&id);
        self.register(plugin)?;
        self.start(&id)?;
        self.authorize_model_for(&grant, &id, call)
    }

    pub fn authorize_orchestrator(
        &self,
        grant: &PluginGrant,
        id: &str,
    ) -> Result<Arc<dyn Orchestrator>> {
        let plugin = self.authorized_plugin(grant, id)?;
        if !grant.capabilities.is_empty() {
            return Err("plugin_orchestrator_permission_denied".into());
        }
        plugin
            .plugin
            .orchestrator()
            .ok_or_else(|| "plugin_orchestrator_missing".into())
    }

    pub fn authorize_preset_router(
        &self,
        grant: &PluginGrant,
        id: &str,
    ) -> Result<Arc<dyn PresetRouter>> {
        let plugin = self.authorized_plugin(grant, id)?;
        if !grant.capabilities.is_empty() {
            return Err("plugin_preset_router_permission_denied".into());
        }
        plugin
            .plugin
            .preset_router()
            .ok_or_else(|| "plugin_preset_router_missing".into())
    }

    pub fn activate_orchestrator(
        &mut self,
        plugin: Arc<dyn Plugin>,
        scope: &str,
    ) -> Result<Arc<dyn Orchestrator>> {
        if scope.trim().is_empty() {
            return Err("invalid_plugin_run_id".into());
        }
        let id = plugin.manifest().id.clone();
        let grant = PluginGrant::for_run(scope).plugin(&id);
        self.register(plugin)?;
        self.start(&id)?;
        self.authorize_orchestrator(&grant, &id)
    }

    pub fn activate_preset_router(
        &mut self,
        plugin: Arc<dyn Plugin>,
        scope: &str,
    ) -> Result<Arc<dyn PresetRouter>> {
        if scope.trim().is_empty() {
            return Err("invalid_plugin_run_id".into());
        }
        let id = plugin.manifest().id.clone();
        let grant = PluginGrant::for_run(scope).plugin(&id);
        self.register(plugin)?;
        self.start(&id)?;
        self.authorize_preset_router(&grant, &id)
    }

    pub fn authorize(&self, grant: &PluginGrant) -> Result<AuthorizedRegistry> {
        if grant.run_id.trim().is_empty() {
            return Err("invalid_plugin_run_id".into());
        }
        let mut registry = CapabilityRegistry::default();
        for plugin_id in &grant.plugins {
            let plugin = self.authorized_plugin(grant, plugin_id)?;
            for capability in plugin.registry.iter() {
                if grant.capabilities.is_empty()
                    || grant.capabilities.contains(&capability.spec().name)
                {
                    registry.register(capability.clone())?;
                }
            }
        }
        Ok(AuthorizedRegistry {
            run_id: grant.run_id.clone(),
            registry,
        })
    }
}

impl Drop for PluginHost {
    fn drop(&mut self) {
        let _ = self.stop_all();
    }
}

#[derive(Clone, Debug, Default)]
pub struct PluginGrant {
    run_id: String,
    plugins: BTreeSet<String>,
    capabilities: BTreeSet<String>,
    permissions: BTreeSet<String>,
}

impl PluginGrant {
    pub fn for_run(run_id: impl Into<String>) -> Self {
        Self {
            run_id: run_id.into(),
            ..Self::default()
        }
    }

    pub fn plugin(mut self, id: impl Into<String>) -> Self {
        self.plugins.insert(id.into());
        self
    }

    pub fn capability(mut self, name: impl Into<String>) -> Self {
        self.capabilities.insert(name.into());
        self
    }

    pub fn permission(mut self, permission: impl Into<String>) -> Self {
        self.permissions.insert(permission.into());
        self
    }
}

#[derive(Clone)]
pub struct AuthorizedRegistry {
    run_id: String,
    registry: CapabilityRegistry,
}

impl AuthorizedRegistry {
    pub fn run_id(&self) -> &str {
        &self.run_id
    }

    pub fn iter(&self) -> impl Iterator<Item = &Capability> {
        self.registry.iter()
    }

    pub fn get(&self, name: &str) -> Option<&Capability> {
        self.registry.get(name)
    }

    pub fn into_registry(self) -> CapabilityRegistry {
        self.registry
    }

    pub async fn invoke(
        &self,
        name: &str,
        arguments: Value,
        cancel: CancellationToken,
    ) -> Result<Output> {
        let context = ant3_plugin_api::tool::Context {
            run_id: self.run_id.clone(),
            source: "plugin".into(),
            event_id: self.run_id.clone(),
            call_id: name.into(),
            task: String::new(),
            original_text: String::new(),
            metadata: Value::Null,
        };
        let output = self
            .get(name)
            .ok_or_else(|| "unknown_capability".to_owned())?
            .invoke_tool(&context, arguments, cancel, &Default::default())
            .await
            .map_err(|error| error.code)?;
        Ok(Output {
            content: output.content,
            changed: output.changed,
        })
    }
}

fn validate_manifest(manifest: &PluginManifest) -> Result<()> {
    validate_name(&manifest.id, "invalid_plugin_id")?;
    validate_name(&manifest.version, "invalid_plugin_version")?;
    if manifest
        .capabilities
        .iter()
        .any(|name| name.trim().is_empty())
    {
        return Err("invalid_plugin_capability".into());
    }
    if manifest.capabilities.len() != manifest.capabilities.iter().collect::<BTreeSet<_>>().len() {
        return Err("duplicate_plugin_capability".into());
    }
    Ok(())
}

fn validate_name(name: &str, error: &str) -> Result<()> {
    if name.is_empty()
        || !name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
    {
        return Err(error.into());
    }
    Ok(())
}

/// Owns the host lifetime for a model capability used by a background service
/// or a single settings request outside the normal Worker run.
pub struct HostedModel {
    _host: PluginHost,
    backend: Arc<dyn ModelBackend>,
}

impl HostedModel {
    pub fn new(plugin: Arc<dyn Plugin>, scope: &str) -> Result<Self> {
        Self::new_for(plugin, scope, ModelCall::default())
    }

    pub fn new_for(plugin: Arc<dyn Plugin>, scope: &str, call: ModelCall) -> Result<Self> {
        let mut host = PluginHost::default();
        let backend = host.activate_model_for(plugin, scope, call)?;
        Ok(Self {
            _host: host,
            backend,
        })
    }
}

#[async_trait::async_trait]
impl ModelBackend for HostedModel {
    fn context_limits(&self) -> ModelContextLimits {
        self.backend.context_limits()
    }
    fn metadata(&self) -> Value {
        self.backend.metadata()
    }
    async fn complete(
        &self,
        input: ModelInput,
        live: &LiveOutput,
        cancel: CancellationToken,
    ) -> ant3_plugin_api::tool::Result<ModelReply> {
        self.backend.complete(input, live, cancel).await
    }
    async fn complete_streamed(
        &self,
        input: ModelInput,
        live: &LiveOutput,
        cancel: CancellationToken,
    ) -> ant3_plugin_api::tool::Result<ModelReply> {
        self.backend.complete_streamed(input, live, cancel).await
    }
    async fn discover_models(&self) -> std::result::Result<Vec<String>, ModelServiceError> {
        self.backend.discover_models().await
    }
    async fn test_connection(&self) -> std::result::Result<(), ModelServiceError> {
        self.backend.test_connection().await
    }
}
