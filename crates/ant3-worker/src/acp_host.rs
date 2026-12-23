use ant3_acp::{
    AcpApprovalProvider, AcpEventSink, AcpHost, AcpWorkspaceChange, AcpWorkspaceProvider,
};
use ant3_plugin_api::permissions::ApprovalMode;
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

pub(super) fn host(
    store: &crate::Host,
    run: &str,
    workspace: &Path,
    selection: crate::tool_assembly::ContextTools,
) -> AcpHost {
    AcpHost::new(
        Arc::new(crate::tool_assembly::ContextHost {
            store: store.clone(),
            run: run.into(),
            selection,
        }),
        Arc::new(WorkspaceHost {
            store: store.clone(),
            workspace: workspace.into(),
        }),
        Arc::new(ApprovalHost {
            store: store.clone(),
        }),
        Arc::new(EventHost {
            store: store.clone(),
        }),
    )
}

pub(super) async fn approve(
    store: &crate::Host,
    run: &str,
    prompt: &str,
    mode: Option<ApprovalMode>,
) -> bool {
    ApprovalHost {
        store: store.clone(),
    }
    .approve(run, prompt, mode)
    .await
}

struct EventHost {
    store: crate::Host,
}

impl AcpEventSink for EventHost {
    fn record(&self, kind: &str, run: &str, body: Value) -> std::result::Result<(), String> {
        self.store
            .record(kind, run, body)
            .map_err(|error| error.1.to_owned())
    }
}

struct ApprovalHost {
    store: crate::Host,
}

#[async_trait::async_trait]
impl AcpApprovalProvider for ApprovalHost {
    async fn approve(&self, run: &str, prompt: &str, mode: Option<ApprovalMode>) -> bool {
        let mode = mode.unwrap_or(ApprovalMode::Ask);
        let Ok(id) = self.store.request_approval_in_mode(run, prompt, mode) else {
            return false;
        };
        loop {
            match self.store.approval_decision(run, &id) {
                Ok(Some(decision)) => return decision,
                Ok(None) => tokio::time::sleep(std::time::Duration::from_millis(350)).await,
                Err(_) => return false,
            }
        }
    }

    fn board_run_without_audit(&self, run: &str) -> bool {
        self.store.board_run(run).ok().flatten().is_some()
            && self
                .store
                .board_audit_job(run)
                .is_ok_and(|job| job.is_none())
    }

    fn default_model(&self, executor: &str) -> Option<String> {
        self.store.default_acp_model(executor)
    }
}

struct WorkspaceHost {
    store: crate::Host,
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
