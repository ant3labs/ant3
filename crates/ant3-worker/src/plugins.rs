use crate::Host;
use ant3::{CancellationToken, Context, Result, Tool, ToolOutput, ToolProgress, ToolSpec};
use ant3_plugin_api::{Capability, Plugin, StaticPlugin};
use ant3_plugin_host::{PluginDirectory, PluginGrant, PluginHost};
use ant3_storage::error::{PResult, fault};
use serde_json::Value;
use std::sync::{Arc, OnceLock};

#[derive(Clone)]
struct RunPluginContext {
    store: Host,
    run: String,
}

fn run_plugin_directory() -> &'static PluginDirectory<RunPluginContext, Arc<dyn Plugin>> {
    static DIRECTORY: OnceLock<PluginDirectory<RunPluginContext, Arc<dyn Plugin>>> =
        OnceLock::new();
    DIRECTORY.get_or_init(|| {
        let mut directory: PluginDirectory<RunPluginContext, Arc<dyn Plugin>> = Default::default();
        directory
            .register("ant3-session", |context| {
                Ok(Arc::new(ant3_session::plugin(Arc::new(
                    super::tool_hosts::ToolHost {
                        store: context.store.clone(),
                        run: context.run.clone(),
                    },
                ))))
            })
            .expect("valid session plugin factory");
        directory
            .register("ant3-search", |context| {
                Ok(Arc::new(ant3_search::plugin(
                    Arc::new(super::tool_hosts::ToolHost {
                        store: context.store.clone(),
                        run: context.run.clone(),
                    }),
                    &context.run,
                )))
            })
            .expect("valid search plugin factory");
        directory
            .register("ant3-automation", |context| {
                Ok(Arc::new(ant3_automation::plugin(Arc::new(
                    super::tool_hosts::ToolHost {
                        store: context.store.clone(),
                        run: context.run.clone(),
                    },
                ))))
            })
            .expect("valid automation plugin factory");
        directory
            .register("ant3-workspace", |context| {
                Ok(Arc::new(crate::workspaces::plugin(
                    context.store.clone(),
                    &context.run,
                )))
            })
            .expect("valid workspace plugin factory");
        directory
            .register("ant3-core", |context| {
                context
                    .store
                    .core_plugin_for_run(&context.run)
                    .map_err(|error| error.1.to_owned())
            })
            .expect("valid core plugin factory");
        directory
    })
}

pub(super) fn run_plugin(id: &str, store: &Host, run: &str) -> PResult<Arc<dyn Plugin>> {
    run_plugin_directory()
        .build(
            id,
            &RunPluginContext {
                store: store.clone(),
                run: run.into(),
            },
        )
        .map_err(|error| fault(500, &error))
}

pub(super) fn register_run_tools(
    host: &mut PluginHost,
    run: &str,
    store: &Host,
    id: &str,
    allows: impl Fn(&str) -> bool,
) -> PResult<Vec<Arc<dyn Tool>>> {
    register_plugin_tools(host, run, run_plugin(id, store, run)?, allows)
}

pub(super) fn tool(capability: Capability) -> Arc<dyn Tool> {
    Arc::new(HarnessTool(capability))
}

/// Register one run-scoped tool plugin and return its authorized capabilities.
pub(super) fn register_tools(
    host: &mut PluginHost,
    run: &str,
    plugin: StaticPlugin,
    allows: impl Fn(&str) -> bool,
) -> PResult<Vec<Arc<dyn Tool>>> {
    register_plugin_tools(host, run, Arc::new(plugin), allows)
}

pub(super) fn register_plugin_tools(
    host: &mut PluginHost,
    run: &str,
    plugin: Arc<dyn Plugin>,
    allows: impl Fn(&str) -> bool,
) -> PResult<Vec<Arc<dyn Tool>>> {
    let id = plugin.manifest().id.clone();
    let names: Vec<_> = plugin
        .manifest()
        .capabilities
        .iter()
        .filter(|name| allows(name))
        .cloned()
        .collect();
    if names.is_empty() {
        return Ok(Vec::new());
    }
    host.register(plugin).map_err(|error| fault(500, &error))?;
    host.start(&id).map_err(|error| fault(500, &error))?;
    let mut grant = PluginGrant::for_run(run).plugin(id);
    for name in names {
        grant = grant.capability(name);
    }
    let authorized = host.authorize(&grant).map_err(|error| fault(403, &error))?;
    Ok(authorized.iter().cloned().map(tool).collect())
}

struct HarnessTool(Capability);

#[async_trait::async_trait]
impl Tool for HarnessTool {
    fn completion(&self, receipt: &ant3::Observation) -> Option<String> {
        self.0.completion(receipt)
    }
    fn spec(&self) -> ToolSpec {
        let spec = self.0.spec();
        ToolSpec {
            name: spec.name.clone(),
            description: spec.description.clone(),
            parameters: spec.parameters.clone(),
            mutates: spec.mutates,
        }
    }

    fn parallel_safe(&self) -> bool {
        self.0.spec().parallel_safe
    }

    async fn execute(
        &self,
        context: &Context,
        arguments: Value,
        cancel: CancellationToken,
    ) -> Result<ToolOutput> {
        self.execute_with_progress(context, arguments, cancel, &ToolProgress::default())
            .await
    }

    async fn execute_with_progress(
        &self,
        context: &Context,
        arguments: Value,
        cancel: CancellationToken,
        progress: &ToolProgress,
    ) -> Result<ToolOutput> {
        self.0
            .invoke_tool(context, arguments, cancel, progress)
            .await
    }
}
