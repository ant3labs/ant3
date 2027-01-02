//! Plugin-agnostic selection and authorization of host-assembled context plugins
//! for native and ACP Runs. `ant3-worker` never enumerates concrete memory or
//! knowledge plugin crates.
use super::grants;
use crate::Host;
use ant3_acp::{AcpContextProvider, AcpContextResources};
use ant3_mcp::mcp::Bridge;
use ant3_plugin_api::Plugin;
use ant3_plugin_api::context::{ContextPluginBundle, ContextSelectionRequest, RunScopeMode};
use ant3_plugin_api::environment::CONTEXT_MCP_SERVER;
use ant3_plugin_host::{AuthorizedRegistry, PluginHost};
use ant3_storage::error::PResult;
use serde_json::json;
use std::sync::Arc;

pub const STDIO_FLAG: &str = "--colony-environment-mcp";

#[derive(Clone)]
pub(crate) struct ContextTools {
    bundle: ContextPluginBundle,
}

impl ContextTools {
    pub(crate) fn for_run(
        store: &Host,
        run: &str,
        board: bool,
        target: bool,
        audit: bool,
        external: bool,
        allows: impl Fn(&str) -> bool,
    ) -> PResult<Self> {
        let request = ContextSelectionRequest {
            mode: if board {
                RunScopeMode::Colony
            } else {
                RunScopeMode::Direct
            },
            board,
            target,
            audit,
            external,
        };
        let bundle = store.context_bundle_for_run(
            run,
            &request,
            crate::prompts::COLONY_MEMORY_GUIDANCE.text,
            &allows,
        )?;
        Ok(Self { bundle })
    }

    pub(crate) fn has_folders(&self) -> bool {
        self.bundle.has_folders
    }

    fn is_empty(&self) -> bool {
        self.bundle.plugins.is_empty() || self.bundle.allowed_tools.is_empty()
    }

    pub(crate) fn names(&self) -> Vec<String> {
        self.bundle.allowed_tools.iter().cloned().collect()
    }

    pub(crate) fn guidance(&self) -> &str {
        &self.bundle.guidance
    }

    pub(crate) fn plugins(&self) -> Vec<Arc<dyn Plugin>> {
        self.bundle.plugins.clone()
    }

    pub(super) fn native_tools(
        &self,
        host: &mut PluginHost,
        run: &str,
    ) -> PResult<Vec<Arc<dyn ant3::Tool>>> {
        if self.is_empty() {
            return Ok(Vec::new());
        }
        let authorized = grants::authorize_context(host, run, self.bundle.plugins.clone())?;
        Ok(authorized
            .iter()
            .filter(|cap| self.bundle.allowed_tools.contains(&cap.spec().name))
            .cloned()
            .map(grants::tool)
            .collect())
    }

    fn mcp_tools(&self, run: &str) -> PResult<(PluginHost, AuthorizedRegistry)> {
        let mut host = PluginHost::default();
        let tools = grants::authorize_context(&mut host, run, self.bundle.plugins.clone())?;
        Ok((host, tools))
    }
}

pub(crate) struct ContextHost {
    pub(crate) store: Host,
    pub(crate) run: String,
    pub(crate) selection: ContextTools,
}

#[async_trait::async_trait]
impl AcpContextProvider for ContextHost {
    async fn prepare(
        &self,
        supports_http: bool,
    ) -> std::result::Result<Option<AcpContextResources>, String> {
        let task_run = self.store.board_run(&self.run).ok().flatten().is_some()
            && self
                .store
                .board_audit_job(&self.run)
                .is_ok_and(|job| job.is_none());
        if !task_run {
            return Ok(None);
        }
        if self.selection.is_empty() {
            return Ok(None);
        }
        let (plugin_host, tools) = self
            .selection
            .mcp_tools(&self.run)
            .map_err(|_| "colony_memory_bridge_failed".to_owned())?;
        let store = self.store.clone();
        let run = self.run.clone();
        let record = Arc::new(move |kind: &str, body| {
            store
                .record(kind, &run, body)
                .map(|_| ())
                .map_err(|error| error.1.to_owned())
        });
        let bridge = Bridge::start(CONTEXT_MCP_SERVER, plugin_host, tools, record)
            .await
            .map_err(|_| "colony_memory_bridge_failed".to_owned())?;
        let server = if supports_http {
            json!({"type":"http","name":CONTEXT_MCP_SERVER,"url":bridge.url(),"headers":[]})
        } else {
            json!({"name":CONTEXT_MCP_SERVER,"command":std::env::current_exe().map_err(|_| "colony_memory_bridge_failed")?,"args":[crate::COLONY_ENVIRONMENT_MCP_FLAG,bridge.url()],"env":[]})
        };
        Ok(Some(AcpContextResources {
            bridge: Some(bridge),
            server: Some(server),
            has_history: self.selection.bundle.has_history,
            history_guidance: self.selection.bundle.history_guidance.clone(),
        }))
    }
}
