//! Stable contracts shared by the Ant³ host and plugin implementations.
//!
//! This crate contains descriptions and handlers only. It does not decide
//! which plugin may run, persist plugin state, or expose a network endpoint.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    future::Future,
    pin::Pin,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};
pub use tokio_util::sync::CancellationToken;

pub mod automation;
pub mod environment;
pub mod execution;
pub mod harness;
pub mod history;
pub mod integration;
pub mod knowledge;
pub mod learning;
pub mod lease;
pub mod memory;
pub mod model;
pub mod observer;
pub mod orchestrator;
pub mod provider;
pub mod runtime;
pub mod security;
pub mod source;
pub mod tool;
pub mod transport;

pub const API_VERSION: &str = "1";
pub type Result<T> = std::result::Result<T, String>;

/// Attach a transient image to a tool response. The host owns the frame
/// storage and decides how the opaque handle is projected into model input.
pub type FrameSink = Arc<dyn Fn(&mut Value, String, String) + Send + Sync>;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum PluginKind {
    Tool,
    Harness,
    Model,
    Core,
    Orchestrator,
    Connector,
    Observer,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PluginManifest {
    pub id: String,
    pub version: String,
    #[serde(default = "default_api_version")]
    pub api_version: String,
    pub kind: PluginKind,
    #[serde(default)]
    pub capabilities: Vec<String>,
    #[serde(default)]
    pub permissions: Vec<String>,
    #[serde(default)]
    pub metadata: Value,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub providers: Vec<provider::ProviderKind>,
    #[serde(default)]
    pub dependencies: Vec<String>,
    #[serde(default)]
    pub config: Option<provider::PluginConfigSchema>,
}

fn default_api_version() -> String {
    API_VERSION.into()
}

impl PluginManifest {
    pub fn new(id: impl Into<String>, version: impl Into<String>, kind: PluginKind) -> Self {
        Self {
            id: id.into(),
            version: version.into(),
            api_version: API_VERSION.into(),
            kind,
            capabilities: Vec::new(),
            permissions: Vec::new(),
            metadata: Value::Null,
            description: String::new(),
            providers: Vec::new(),
            dependencies: Vec::new(),
            config: None,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PluginState {
    Registered,
    Starting,
    Ready,
    Stopping,
    Stopped,
    Failed,
}

#[derive(Clone)]
pub struct Spec {
    pub name: String,
    pub description: String,
    pub parameters: Value,
    pub mutates: bool,
    pub parallel_safe: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Output {
    pub content: Value,
    pub changed: bool,
}

impl Output {
    pub fn read(content: Value) -> Self {
        Self {
            content,
            changed: false,
        }
    }
}

type Call = Pin<Box<dyn Future<Output = Result<Output>> + Send>>;
type Handler = dyn Fn(Value, CancellationToken) -> Call + Send + Sync;

#[derive(Clone)]
enum CapabilityHandler {
    Json(Arc<Handler>),
    Tool(Arc<dyn tool::Tool>),
}

#[derive(Clone)]
pub struct Capability {
    spec: Spec,
    handler: CapabilityHandler,
    revocation: Arc<AtomicBool>,
}

impl Capability {
    pub fn new<F, Fut>(spec: Spec, handler: F) -> Self
    where
        F: Fn(Value, CancellationToken) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<Output>> + Send + 'static,
    {
        Self {
            spec,
            handler: CapabilityHandler::Json(Arc::new(move |arguments, cancel| {
                Box::pin(handler(arguments, cancel))
            })),
            revocation: Arc::new(AtomicBool::new(true)),
        }
    }

    /// Preserve a tool's structured errors, execution context and progress.
    pub fn from_tool(tool: Arc<dyn tool::Tool>) -> Self {
        let spec = tool.spec();
        Self {
            spec: Spec {
                name: spec.name,
                description: spec.description,
                parameters: spec.parameters,
                mutates: spec.mutates,
                parallel_safe: tool.parallel_safe(),
            },
            handler: CapabilityHandler::Tool(tool),
            revocation: Arc::new(AtomicBool::new(true)),
        }
    }

    /// Attach a lifecycle token owned by Plugin Host. All cloned capabilities
    /// observe the same token, including copies already handed to a Harness.
    pub fn with_revocation(mut self, token: Arc<AtomicBool>) -> Self {
        self.revocation = token;
        self
    }

    pub fn revoke(&self) {
        self.revocation.store(false, Ordering::Release);
    }

    fn active(&self) -> bool {
        self.revocation.load(Ordering::Acquire)
    }

    pub async fn invoke_tool(
        &self,
        context: &tool::Context,
        arguments: Value,
        cancel: CancellationToken,
        progress: &tool::ToolProgress,
    ) -> tool::Result<tool::ToolOutput> {
        if !self.active() {
            return Err(tool::Error::new("plugin_revoked").before_execution(tool::ToolRetry::DoNotRetry));
        }
        if let CapabilityHandler::Tool(tool) = &self.handler {
            if !arguments.is_object() {
                return Err(tool::Error::new("invalid_tool_arguments").before_execution(tool::ToolRetry::CorrectArguments));
            }
            if cancel.is_cancelled() {
                return Err(tool::Error::new("cancelled").before_execution(tool::ToolRetry::DoNotRetry));
            }
            let output = tool
                .execute_with_progress(context, arguments, cancel, progress)
                .await?;
            if output.changed && !self.spec.mutates {
                return Err(tool::Error::new("invalid_read_only_tool_output"));
            }
            return Ok(output);
        }
        let output = self
            .invoke(arguments, cancel)
            .await
            .map_err(tool::Error::new)?;
        Ok(tool::ToolOutput {
            content: output.content,
            changed: output.changed,
        })
    }

    pub fn completion(&self, receipt: &tool::Observation) -> Option<String> {
        match &self.handler {
            CapabilityHandler::Tool(tool) => tool.completion(receipt),
            CapabilityHandler::Json(_) => None,
        }
    }

    pub fn spec(&self) -> &Spec {
        &self.spec
    }

    pub fn named(mut self, name: &str) -> Self {
        self.spec.name = name.into();
        self
    }

    pub async fn invoke(&self, arguments: Value, cancel: CancellationToken) -> Result<Output> {
        if !self.active() {
            return Err("plugin_revoked".into());
        }
        if !arguments.is_object() {
            return Err("invalid_tool_arguments".into());
        }
        if cancel.is_cancelled() {
            return Err("cancelled".into());
        }
        let CapabilityHandler::Json(handler) = &self.handler else {
            return Err("tool_context_required".into());
        };
        let call = handler(arguments, cancel.clone());
        let output = if self.spec.mutates {
            call.await?
        } else {
            tokio::select! {
                _ = cancel.cancelled() => return Err("cancelled".into()),
                output = call => output?,
            }
        };
        if output.changed && !self.spec.mutates {
            return Err("invalid_read_only_tool_output".into());
        }
        Ok(output)
    }
}

pub trait Plugin: Send + Sync {
    fn manifest(&self) -> &PluginManifest;
    fn capabilities(&self) -> Vec<Capability>;

    fn model_backend(&self) -> Option<Arc<dyn model::ModelBackend>> {
        None
    }

    fn orchestrator(&self) -> Option<Arc<dyn orchestrator::Orchestrator>> {
        None
    }

    fn preset_router(&self) -> Option<Arc<dyn orchestrator::PresetRouter>> {
        None
    }

    fn transport_provider(&self) -> Option<Arc<dyn transport::TransportProvider>> {
        None
    }

    fn automation_provider(&self) -> Option<Arc<dyn automation::AutomationProvider>> {
        None
    }

    fn memory_provider(&self) -> Option<Arc<dyn memory::MemoryProvider>> {
        None
    }

    fn knowledge_provider(&self) -> Option<Arc<dyn knowledge::KnowledgeProvider>> {
        None
    }

    fn observer_provider(&self) -> Option<Arc<dyn observer::ObserverProvider>> {
        None
    }

    fn integration_provider(&self) -> Option<Arc<dyn integration::IntegrationProvider>> {
        None
    }

    fn start(&self) -> Result<()> {
        Ok(())
    }

    fn stop(&self) -> Result<()> {
        Ok(())
    }
}

pub struct StaticPlugin {
    manifest: PluginManifest,
    capabilities: Vec<Capability>,
    automation_provider: Option<Arc<dyn automation::AutomationProvider>>,
    memory_provider: Option<Arc<dyn memory::MemoryProvider>>,
    knowledge_provider: Option<Arc<dyn knowledge::KnowledgeProvider>>,
    observer_provider: Option<Arc<dyn observer::ObserverProvider>>,
    integration_provider: Option<Arc<dyn integration::IntegrationProvider>>,
}

impl StaticPlugin {
    pub fn from_tools(id: &str, tools: Vec<Arc<dyn tool::Tool>>) -> Self {
        Self::new(
            PluginManifest::new(id, "1.0.0", PluginKind::Tool),
            tools.into_iter().map(Capability::from_tool).collect(),
        )
    }

    pub fn new(mut manifest: PluginManifest, capabilities: Vec<Capability>) -> Self {
        manifest.capabilities = capabilities
            .iter()
            .map(|capability| capability.spec().name.clone())
            .collect();
        Self {
            manifest,
            capabilities,
            automation_provider: None,
            memory_provider: None,
            knowledge_provider: None,
            observer_provider: None,
            integration_provider: None,
        }
    }

    pub fn with_description(mut self, description: impl Into<String>) -> Self {
        self.manifest.description = description.into();
        self
    }

    pub fn with_dependencies(mut self, dependencies: &[&str]) -> Self {
        self.manifest.dependencies = dependencies
            .iter()
            .map(|value| (*value).to_owned())
            .collect();
        self
    }

    pub fn with_config(mut self, config: provider::PluginConfigSchema) -> Self {
        self.manifest.config = Some(config);
        self
    }

    fn push_provider_kind(&mut self, kind: provider::ProviderKind) {
        if !self.manifest.providers.contains(&kind) {
            self.manifest.providers.push(kind);
        }
    }

    pub fn with_automation_provider(
        mut self,
        provider: Arc<dyn automation::AutomationProvider>,
    ) -> Self {
        self.push_provider_kind(provider::ProviderKind::Automation);
        self.automation_provider = Some(provider);
        self
    }

    pub fn with_memory_provider(mut self, provider: Arc<dyn memory::MemoryProvider>) -> Self {
        self.push_provider_kind(provider::ProviderKind::Memory);
        self.memory_provider = Some(provider);
        self
    }

    pub fn with_knowledge_provider(
        mut self,
        provider: Arc<dyn knowledge::KnowledgeProvider>,
    ) -> Self {
        self.push_provider_kind(provider::ProviderKind::Knowledge);
        self.knowledge_provider = Some(provider);
        self
    }

    pub fn with_observer_provider(mut self, provider: Arc<dyn observer::ObserverProvider>) -> Self {
        self.push_provider_kind(provider::ProviderKind::Observer);
        self.observer_provider = Some(provider);
        self
    }

    pub fn with_integration_provider(
        mut self,
        provider: Arc<dyn integration::IntegrationProvider>,
    ) -> Self {
        self.push_provider_kind(provider::ProviderKind::Integration);
        self.integration_provider = Some(provider);
        self
    }
}

impl Plugin for StaticPlugin {
    fn manifest(&self) -> &PluginManifest {
        &self.manifest
    }

    fn capabilities(&self) -> Vec<Capability> {
        self.capabilities.clone()
    }

    fn automation_provider(&self) -> Option<Arc<dyn automation::AutomationProvider>> {
        self.automation_provider.clone()
    }

    fn memory_provider(&self) -> Option<Arc<dyn memory::MemoryProvider>> {
        self.memory_provider.clone()
    }

    fn knowledge_provider(&self) -> Option<Arc<dyn knowledge::KnowledgeProvider>> {
        self.knowledge_provider.clone()
    }

    fn observer_provider(&self) -> Option<Arc<dyn observer::ObserverProvider>> {
        self.observer_provider.clone()
    }

    fn integration_provider(&self) -> Option<Arc<dyn integration::IntegrationProvider>> {
        self.integration_provider.clone()
    }
}

pub mod error;
pub mod identity;
pub mod permissions;
pub mod workspace;
