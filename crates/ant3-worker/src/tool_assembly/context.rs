//! Dynamic selection and authorization of Memory & Knowledge context plugins
//! for native and ACP Runs.
use super::{
    factories, grants,
    hosts::{history_host, knowledge_host, memory_host},
};
use crate::Host;
use ant3_acp::{AcpContextProvider, AcpContextResources};
use ant3_mcp::mcp::Bridge;
use ant3_plugin_api::context::RunScopeMode;
use ant3_plugin_api::environment::CONTEXT_MCP_SERVER;
use ant3_plugin_host::{AuthorizedRegistry, PluginHost};
use ant3_storage::error::{PResult, fault};
use serde_json::json;

pub const STDIO_FLAG: &str = "--colony-environment-mcp";

#[derive(Clone, Copy)]
pub(crate) struct ContextTools {
    pub(super) mode: RunScopeMode,
    pub(super) knowledge: bool,
    pub(super) has_folders: bool,
    pub(super) memory: bool,
    pub(super) history: bool,
    pub(super) allow_memory_write: bool,
    pub(super) allow_knowledge_write: bool,
}

impl ContextTools {
    pub(crate) fn for_run(
        store: &Host,
        board: bool,
        target: bool,
        audit: bool,
        external: bool,
        allows: impl Fn(&str) -> bool,
    ) -> Self {
        let mode = if board {
            RunScopeMode::Colony
        } else {
            RunScopeMode::Direct
        };
        let has_folders = store
            .colony_folders()
            .is_ok_and(|folders| !folders.is_empty());
        let knowledge = !audit
            && store
                .contribution_active("tool", ant3_knowledge::TOOL_NAME)
                .unwrap_or(false)
            && allows(ant3_knowledge::TOOL_NAME);
        let memory = !audit
            && store
                .contribution_active("tool", ant3_memory::TOOL_SEARCH)
                .unwrap_or(false)
            && allows(ant3_memory::TOOL_SEARCH);
        let history = (target || (external && board))
            && !audit
            && store
                .contribution_active("tool", ant3_memory::TOOL_NAME)
                .unwrap_or(false)
            && ant3_memory::history_available(history_host(store).as_ref())
            && allows(ant3_memory::TOOL_NAME);
        let allow_memory_write = memory
            && store
                .contribution_active("tool", ant3_memory::TOOL_SAVE)
                .unwrap_or(false)
            && allows(ant3_memory::TOOL_SAVE);
        let allow_knowledge_write = knowledge
            && store
                .contribution_active("tool", ant3_knowledge::TOOL_SAVE)
                .unwrap_or(false)
            && allows(ant3_knowledge::TOOL_SAVE);
        Self {
            mode,
            knowledge,
            has_folders,
            memory,
            history,
            allow_memory_write,
            allow_knowledge_write,
        }
    }

    fn is_empty(self) -> bool {
        !self.knowledge && !self.memory && !self.history
    }

    pub(crate) fn names(self) -> Vec<&'static str> {
        [
            (self.knowledge, ant3_knowledge::TOOL_NAME),
            (self.knowledge, ant3_knowledge::TOOL_READ),
            (self.allow_knowledge_write, ant3_knowledge::TOOL_SAVE),
            (self.memory, ant3_memory::TOOL_SEARCH),
            (self.memory, ant3_memory::TOOL_READ),
            (self.allow_memory_write, ant3_memory::TOOL_SAVE),
            (self.history, ant3_memory::TOOL_NAME),
        ]
        .into_iter()
        .filter_map(|(enabled, name)| enabled.then_some(name))
        .collect()
    }

    pub(crate) fn guidance(self, store: &Host, external: bool) -> PResult<String> {
        let mut result = String::new();
        if self.knowledge {
            result.push_str(
                &ant3_knowledge::guidance(
                    knowledge_host(store).as_ref(),
                    external,
                    crate::prompts::COLONY_MEMORY_GUIDANCE.text,
                )
                .map_err(|error| fault(500, &error))?,
            );
        }
        if (self.memory || self.history) && !external {
            result.push_str(&ant3_memory::guidance(self.history));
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
        let authorized =
            grants::authorize_context(host, run, factories::context_plugins(store, run, self))?;
        Ok(authorized
            .iter()
            .filter(|cap| self.allows_capability(&cap.spec().name))
            .cloned()
            .map(grants::tool)
            .collect())
    }

    fn allows_capability(self, name: &str) -> bool {
        match name {
            ant3_memory::TOOL_SAVE => self.allow_memory_write,
            ant3_knowledge::TOOL_SAVE => self.allow_knowledge_write,
            ant3_memory::TOOL_SEARCH | ant3_memory::TOOL_READ => self.memory,
            ant3_memory::TOOL_NAME => self.history,
            ant3_knowledge::TOOL_NAME | ant3_knowledge::TOOL_READ => self.knowledge,
            _ => true,
        }
    }

    fn mcp_tools(self, store: &Host, run: &str) -> PResult<(PluginHost, AuthorizedRegistry)> {
        let mut host = PluginHost::default();
        let tools = grants::authorize_context(
            &mut host,
            run,
            factories::context_plugins(store, run, self),
        )?;
        Ok((host, tools))
    }

    #[allow(dead_code)]
    pub(super) fn memory_host_arc(store: &Host) -> std::sync::Arc<dyn ant3_plugin_api::context::MemoryToolHost> {
        memory_host(store)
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
        let selection = self.selection;
        if selection.is_empty() {
            return Ok(None);
        }
        let (plugin_host, tools) = selection
            .mcp_tools(&self.store, &self.run)
            .map_err(|_| "colony_memory_bridge_failed".to_owned())?;
        let store = self.store.clone();
        let run = self.run.clone();
        let record = std::sync::Arc::new(move |kind: &str, body| {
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
            has_history: selection.history,
            history_guidance: (selection.memory || selection.history)
                .then(|| ant3_memory::guidance(selection.history)),
        }))
    }
}
