use ant3::{NativeHarnessBackend, Registry};
use ant3_acp::{AcpExecutors, AcpHarnessBackend, AcpHost};
use ant3_plugin_api::{execution::AgentChoice, harness::HarnessBackend, permissions::ApprovalMode};
use ant3_plugin_host::PluginDirectory;
use ant3_storage::error::{PResult, fault};
use std::{
    path::PathBuf,
    sync::{Arc, OnceLock},
};

#[derive(Clone)]
pub(super) struct HarnessContext {
    pub registry: Option<Registry>,
    pub executors: Option<AcpExecutors>,
    pub workspace: Option<PathBuf>,
    pub choice: Option<AgentChoice>,
    pub mode: Option<ApprovalMode>,
    pub host: Option<AcpHost>,
}

impl HarnessContext {
    pub fn native() -> Self {
        Self {
            registry: None,
            executors: None,
            workspace: None,
            choice: None,
            mode: None,
            host: None,
        }
    }

    pub fn native_with_registry(registry: Registry) -> Self {
        Self {
            registry: Some(registry),
            ..Self::native()
        }
    }
}

fn directory() -> &'static PluginDirectory<HarnessContext, Arc<dyn HarnessBackend>> {
    static DIRECTORY: OnceLock<PluginDirectory<HarnessContext, Arc<dyn HarnessBackend>>> =
        OnceLock::new();
    DIRECTORY.get_or_init(|| {
        let mut directory: PluginDirectory<HarnessContext, Arc<dyn HarnessBackend>> =
            Default::default();
        directory
            .register("ant3-native-harness", |context| {
                Ok(Arc::new(NativeHarnessBackend::with_registry(
                    context.registry.clone().unwrap_or_default(),
                )))
            })
            .expect("valid native harness factory");
        directory
            .register("ant3-acp", |context| {
                let executors = context
                    .executors
                    .clone()
                    .ok_or_else(|| "acp_executors_missing".to_owned())?;
                let workspace = context
                    .workspace
                    .clone()
                    .ok_or_else(|| "acp_workspace_missing".to_owned())?;
                let choice = context
                    .choice
                    .clone()
                    .ok_or_else(|| "acp_agent_choice_missing".to_owned())?;
                let host = context
                    .host
                    .clone()
                    .ok_or_else(|| "acp_host_missing".to_owned())?;
                Ok(Arc::new(AcpHarnessBackend::new(
                    executors,
                    workspace,
                    choice,
                    context.mode,
                    host,
                )))
            })
            .expect("valid ACP harness factory");
        directory
    })
}

pub(super) fn backend(id: &str, context: HarnessContext) -> PResult<Arc<dyn HarnessBackend>> {
    directory()
        .build(id, &context)
        .map_err(|error| fault(500, &error))
}
