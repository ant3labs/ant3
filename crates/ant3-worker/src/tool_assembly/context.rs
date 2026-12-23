//! Shared selection and authorization of Knowledge/Memory for native and ACP Runs.
use super::{
    factories::{self, ContextTransport},
    grants,
    hosts::{history_host, knowledge_host},
};
use crate::Host;
use ant3_acp::{AcpContextProvider, AcpContextResources};
use ant3_mcp::mcp::Bridge;
use ant3_plugin_host::{AuthorizedRegistry, PluginHost};
use ant3_storage::error::{PResult, fault};
use serde_json::json;

pub const STDIO_FLAG: &str = "--colony-environment-mcp";

#[derive(Clone, Copy)]
pub(crate) struct ContextTools {
    pub(super) knowledge: bool,
    pub(super) history: bool,
}

impl ContextTools {
    fn available(store: &Host, knowledge_allowed: bool, history_allowed: bool) -> Self {
        Self {
            knowledge: knowledge_allowed
                && ant3_knowledge::available(knowledge_host(store).as_ref()),
            history: history_allowed && ant3_memory::available(history_host(store).as_ref()),
        }
    }

    pub(crate) fn for_run(
        store: &Host,
        board: bool,
        target: bool,
        audit: bool,
        external: bool,
    ) -> Self {
        Self::available(store, board && !audit, target && !audit && !external)
    }

    fn is_empty(self) -> bool {
        !self.knowledge && !self.history
    }

    pub(crate) fn guidance(self, store: &Host, external: bool) -> PResult<String> {
        let mut result = String::new();
        if self.knowledge {
            let tool = if external {
                ant3_knowledge::MCP_TOOL_NAME
            } else {
                ant3_knowledge::TOOL_NAME
            };
            result.push_str(
                &ant3_knowledge::guidance(
                    knowledge_host(store).as_ref(),
                    external,
                    tool,
                    crate::prompts::COLONY_MEMORY_GUIDANCE.text,
                )
                .map_err(|error| fault(500, &error))?,
            );
        }
        if self.history {
            result.push_str(&ant3_memory::guidance(ant3_memory::TOOL_NAME));
        }
        Ok(result)
    }

    pub(super) fn native_tools(
        self,
        host: &mut PluginHost,
        store: &Host,
        run: &str,
    ) -> PResult<Vec<std::sync::Arc<dyn ant3::Tool>>> {
        if self.is_empty() {
            return Ok(Vec::new());
        }
        let authorized = grants::authorize_context(
            host,
            run,
            factories::context_plugins(store, run, self, ContextTransport::Native),
        )?;
        Ok(authorized.iter().cloned().map(grants::tool).collect())
    }

    fn mcp_tools(self, store: &Host, run: &str) -> PResult<(PluginHost, AuthorizedRegistry)> {
        let mut host = PluginHost::default();
        let tools = grants::authorize_context(
            &mut host,
            run,
            factories::context_plugins(store, run, self, ContextTransport::Mcp),
        )?;
        Ok((host, tools))
    }
}

pub(crate) struct ContextHost {
    pub(crate) store: Host,
    pub(crate) run: String,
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
        let selection = ContextTools::available(&self.store, true, true);
        if selection.is_empty() {
            return Ok(None);
        }
        let (plugin_host, tools) = selection
            .mcp_tools(&self.store, &self.run)
            .map_err(|_| "colony_memory_bridge_failed".to_owned())?;
        let bridge = Bridge::start("ant3_colony_environment", plugin_host, tools)
            .await
            .map_err(|_| "colony_memory_bridge_failed".to_owned())?;
        let server = if supports_http {
            json!({"type":"http","name":"ant3_colony_environment","url":bridge.url(),"headers":[]})
        } else {
            json!({"name":"ant3_colony_environment","command":std::env::current_exe().map_err(|_| "colony_memory_bridge_failed")?,"args":[crate::COLONY_ENVIRONMENT_MCP_FLAG,bridge.url()],"env":[]})
        };
        Ok(Some(AcpContextResources {
            bridge: Some(bridge),
            server: Some(server),
            has_history: selection.history,
            history_guidance: selection
                .history
                .then(|| ant3_memory::guidance(ant3_memory::MCP_TOOL_NAME)),
        }))
    }
}
