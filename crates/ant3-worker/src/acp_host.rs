use ant3_acp::{
    AcpContextProvider, AcpContextResources, AcpHost, AcpWorkspaceChange,
    AcpWorkspaceProvider,
};
use ant3_mcp::mcp::Bridge;
use serde_json::{Value, json};
use std::{path::{Path, PathBuf}, sync::Arc};

pub(super) fn host(store: &ant3_platform::store::Store, run: &str, workspace: &Path) -> AcpHost {
    AcpHost::new(
        Arc::new(ContextHost { store: store.clone(), run: run.into() }),
        Arc::new(WorkspaceHost { store: store.clone(), workspace: workspace.into() }),
    )
}

struct ContextHost {
    store: ant3_platform::store::Store,
    run: String,
}

#[async_trait::async_trait]
impl AcpContextProvider for ContextHost {
    async fn prepare(&self, supports_http: bool) -> std::result::Result<Option<AcpContextResources>, String> {
        let task_run = self.store.board_run(&self.run).ok().flatten().is_some()
            && self.store.board_audit_job(&self.run).is_ok_and(|job| job.is_none());
        if !task_run {
            return Ok(None);
        }
        let memory = crate::colony_memory::Memory::new(&self.store, &self.run);
        let history = crate::colony_memory::History::new(&self.store, &self.run);
        if memory.is_none() && history.is_none() {
            return Ok(None);
        }
        let has_history = history.is_some();
        let tools = crate::colony_memory::mcp_tools(memory, history)
            .map_err(|_| "colony_memory_bridge_failed".to_owned())?;
        let bridge = Bridge::start("ant3_colony_environment", tools)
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
            has_history,
            history_guidance: has_history.then(|| crate::colony_memory::History::guidance(crate::colony_memory::NATIVE_HISTORY_NAME)),
        }))
    }
}

struct WorkspaceHost {
    store: ant3_platform::store::Store,
    workspace: PathBuf,
}

struct Change(crate::workspaces::changes::CommandChange);

#[async_trait::async_trait]
impl AcpWorkspaceChange for Change {
    fn set_temp(&self, command: &mut tokio::process::Command) {
        self.0.set_temp(command);
    }

    async fn finish(self: Box<Self>) {
        self.0.finish().await;
    }
}

#[async_trait::async_trait]
impl AcpWorkspaceProvider for WorkspaceHost {
    async fn start(
        &self,
        delivery: &str,
        _root: &Path,
        paths: &Value,
    ) -> ant3::Result<Option<Box<dyn AcpWorkspaceChange>>> {
        crate::workspaces::changes::CommandChange::start(
            &self.store,
            delivery,
            &self.workspace,
            paths,
        )
        .await
        .map(|change| change.map(|change| Box::new(Change(change)) as Box<dyn AcpWorkspaceChange>))
    }

    fn tracking_schema(&self) -> Value {
        json!({"type":"array","maxItems":32,
            "items":{"type":"string","minLength":1,"maxLength":512},
            "description":"Optional regular files this call intends to change, relative to ANT3_WORKSPACE."})
    }
}
