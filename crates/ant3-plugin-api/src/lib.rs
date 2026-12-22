//! Stable contracts shared by the Ant³ host and plugin implementations.
//!
//! This crate contains descriptions and handlers only. It does not decide
//! which plugin may run, persist plugin state, or expose a network endpoint.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{future::Future, pin::Pin, sync::Arc};
pub use tokio_util::sync::CancellationToken;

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
pub struct Capability {
    spec: Spec,
    handler: Arc<Handler>,
}

impl Capability {
    pub fn new<F, Fut>(spec: Spec, handler: F) -> Self
    where
        F: Fn(Value, CancellationToken) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<Output>> + Send + 'static,
    {
        Self {
            spec,
            handler: Arc::new(move |arguments, cancel| Box::pin(handler(arguments, cancel))),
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
        if !arguments.is_object() {
            return Err("invalid_tool_arguments".into());
        }
        if cancel.is_cancelled() {
            return Err("cancelled".into());
        }
        let call = (self.handler)(arguments, cancel.clone());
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
}

impl StaticPlugin {
    pub fn new(mut manifest: PluginManifest, capabilities: Vec<Capability>) -> Self {
        manifest.capabilities = capabilities
            .iter()
            .map(|capability| capability.spec().name.clone())
            .collect();
        Self {
            manifest,
            capabilities,
        }
    }
}

impl Plugin for StaticPlugin {
    fn manifest(&self) -> &PluginManifest {
        &self.manifest
    }

    fn capabilities(&self) -> Vec<Capability> {
        self.capabilities.clone()
    }
}
