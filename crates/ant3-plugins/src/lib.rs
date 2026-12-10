//! Internal capabilities callable from Rust or an MCP adapter.
//! Hosts supply task-scoped dependencies when constructing capabilities.

#[cfg(feature = "mcp")]
pub mod mcp;

use serde_json::Value;
use std::{
    collections::{BTreeMap, btree_map::Entry},
    future::Future,
    pin::Pin,
    sync::Arc,
};

pub use tokio_util::sync::CancellationToken;

pub type Result<T> = std::result::Result<T, String>;
type Call = Pin<Box<dyn Future<Output = Result<Output>> + Send>>;
type Handler = dyn Fn(Value, CancellationToken) -> Call + Send + Sync;

#[derive(Clone)]
pub struct Spec {
    pub name: String,
    pub description: String,
    pub parameters: Value,
    pub mutates: bool,
    pub parallel_safe: bool,
}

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
        // Write handlers own cancellation after dispatch so they can report a known
        // result or an unknown outcome without the host replacing that result.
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

#[derive(Clone, Default)]
pub struct Registry(BTreeMap<String, Capability>);

impl Registry {
    pub fn register(&mut self, capability: Capability) -> Result<()> {
        let name = &capability.spec().name;
        if name.is_empty()
            || !name
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
        {
            return Err("invalid_tool_name".into());
        }
        match self.0.entry(name.clone()) {
            Entry::Vacant(entry) => {
                entry.insert(capability);
                Ok(())
            }
            Entry::Occupied(_) => Err("duplicate_tool_name".into()),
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
            .ok_or_else(|| "unknown_tool".to_owned())?
            .invoke(arguments, cancel)
            .await
    }
}
