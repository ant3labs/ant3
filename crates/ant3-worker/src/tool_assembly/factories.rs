//! Built-in run-scoped plugin directories and factories.
use super::{
    context::ContextTools,
    hosts::{BrowserHost, ToolHost, WorkspaceHost, history_host, knowledge_host},
    interaction::Frames,
};
use crate::Host;
use ant3_plugin_api::{Plugin, StaticPlugin};
use ant3_plugin_host::PluginDirectory;
use ant3_storage::error::{PResult, fault};
use std::{
    path::PathBuf,
    sync::{Arc, OnceLock},
};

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
                Ok(Arc::new(ant3_session::plugin(Arc::new(ToolHost {
                    store: context.store.clone(),
                    run: context.run.clone(),
                }))))
            })
            .expect("valid session plugin factory");
        directory
            .register("ant3-automation", |context| {
                Ok(Arc::new(ant3_automation::plugin(Arc::new(ToolHost {
                    store: context.store.clone(),
                    run: context.run.clone(),
                }))))
            })
            .expect("valid automation plugin factory");
        directory
            .register("ant3-workspace", |context| {
                Ok(Arc::new(ant3_workspace::plugin(Arc::new(WorkspaceHost {
                    store: context.store.clone(),
                    run: context.run.clone(),
                }))))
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

#[derive(Clone)]
struct LocalPluginContext {
    store: Host,
    run: String,
    root: PathBuf,
    shell_cwd: Option<PathBuf>,
}

fn local_plugin_directory()
-> &'static ant3_plugin_host::PluginDirectory<LocalPluginContext, ant3_plugin_api::StaticPlugin> {
    static DIRECTORY: OnceLock<
        ant3_plugin_host::PluginDirectory<LocalPluginContext, ant3_plugin_api::StaticPlugin>,
    > = OnceLock::new();
    DIRECTORY.get_or_init(|| {
        let mut directory: ant3_plugin_host::PluginDirectory<
            LocalPluginContext,
            ant3_plugin_api::StaticPlugin,
        > = Default::default();
        directory
            .register("ant3-filesystem", |context| {
                let host = Arc::new(ToolHost {
                    store: context.store.clone(),
                    run: context.run.clone(),
                });
                Ok(ant3_filesystem::plugin(host, context.root.clone()))
            })
            .expect("valid filesystem plugin factory");
        directory
            .register("ant3-shell", |context| {
                let host = Arc::new(ToolHost {
                    store: context.store.clone(),
                    run: context.run.clone(),
                });
                Ok(ant3_shell::plugin(
                    host,
                    &context.run,
                    context.root.clone(),
                    context.shell_cwd.clone(),
                ))
            })
            .expect("valid shell plugin factory");
        directory
    })
}

pub(super) fn local_plugins(
    store: &Host,
    run: &str,
    root: PathBuf,
    shell_cwd: Option<PathBuf>,
) -> PResult<Vec<StaticPlugin>> {
    local_plugin_directory()
        .build_all(&LocalPluginContext {
            store: store.clone(),
            run: run.into(),
            root,
            shell_cwd,
        })
        .map_err(|error| fault(500, &error))
}

#[derive(Clone)]
struct InteractionContext {
    frames: Frames,
    store: Host,
    run: String,
    root: std::path::PathBuf,
    research: ant3_search::RunResearch,
}

fn interaction_directory() -> &'static PluginDirectory<InteractionContext, StaticPlugin> {
    static DIRECTORY: OnceLock<PluginDirectory<InteractionContext, StaticPlugin>> = OnceLock::new();
    DIRECTORY.get_or_init(|| {
        let mut directory: PluginDirectory<InteractionContext, StaticPlugin> =
            PluginDirectory::default();
        directory
            .register("ant3-browser", |context| {
                let sink = super::interaction::frame_sink(&context.frames);
                let host = Arc::new(ToolHost {
                    store: context.store.clone(),
                    run: context.run.clone(),
                });
                Ok(ant3_browser::plugin_with_web(
                    Arc::new(BrowserHost {
                        store: context.store.clone(),
                        root: context.root.clone(),
                    }),
                    sink,
                    host,
                    &context.run,
                    &context.research,
                ))
            })
            .expect("valid browser plugin factory");
        directory
            .register("ant3-documents", |context| {
                let sink = super::interaction::frame_sink(&context.frames);
                let host = Arc::new(ToolHost {
                    store: context.store.clone(),
                    run: context.run.clone(),
                });
                Ok(ant3_documents::plugin(sink, host, context.root.clone()))
            })
            .expect("valid documents plugin factory");
        directory
            .register("ant3-media", |context| {
                let sink = super::interaction::frame_sink(&context.frames);
                let host = Arc::new(ToolHost {
                    store: context.store.clone(),
                    run: context.run.clone(),
                });
                Ok(ant3_media::plugin(sink, host, context.root.clone()))
            })
            .expect("valid media plugin factory");
        directory
            .register("ant3-image", |context| {
                let sink = super::interaction::frame_sink(&context.frames);
                let host = Arc::new(ToolHost {
                    store: context.store.clone(),
                    run: context.run.clone(),
                });
                Ok(ant3_image::plugin(sink, host, context.root.clone()))
            })
            .expect("valid image plugin factory");
        directory
            .register("ant3-analysis", |context| {
                let sink = super::interaction::frame_sink(&context.frames);
                let host = Arc::new(ToolHost {
                    store: context.store.clone(),
                    run: context.run.clone(),
                });
                Ok(ant3_analysis::plugin(sink, host, context.root.clone()))
            })
            .expect("valid analysis plugin factory");
        #[cfg(all(target_os = "macos", feature = "desktop"))]
        directory
            .register("ant3-computer-use", |context| {
                Ok(ant3_computer_use::plugin(super::interaction::frame_sink(
                    &context.frames,
                )))
            })
            .expect("valid computer-use plugin factory");
        directory
    })
}

pub(super) fn interaction_plugins(
    frames: Frames,
    store: &Host,
    run: &str,
    root: std::path::PathBuf,
    research: ant3_search::RunResearch,
) -> PResult<Vec<StaticPlugin>> {
    interaction_directory()
        .build_all(&InteractionContext {
            frames,
            store: store.clone(),
            run: run.into(),
            root,
            research,
        })
        .map_err(|error| fault(500, &error))
}

#[derive(Clone, Copy)]
pub(super) enum ContextTransport {
    Native,
    Mcp,
}

pub(super) fn context_plugins(
    store: &Host,
    run: &str,
    selection: ContextTools,
    transport: ContextTransport,
) -> Vec<StaticPlugin> {
    let mut plugins = Vec::new();
    if selection.knowledge {
        let host = knowledge_host(store);
        plugins.push(match transport {
            ContextTransport::Native => ant3_knowledge::plugin(host, run),
            ContextTransport::Mcp => ant3_knowledge::mcp_plugin(host, run),
        });
    }
    if selection.history {
        let host = history_host(store);
        plugins.push(match transport {
            ContextTransport::Native => ant3_memory::plugin(host, run),
            ContextTransport::Mcp => ant3_memory::mcp_plugin(host, run),
        });
    }
    plugins
}

pub(super) fn search_plugin(
    store: &Host,
    run: &str,
    research: &ant3_search::RunResearch,
) -> StaticPlugin {
    ant3_search::plugin(
        Arc::new(ToolHost {
            store: store.clone(),
            run: run.into(),
        }),
        run,
        research,
    )
}

pub(super) fn scratch_plugin(store: &Host, run: &str, root: PathBuf) -> StaticPlugin {
    ant3_workspace::scratch_plugin(
        Arc::new(ToolHost {
            store: store.clone(),
            run: run.into(),
        }),
        root,
    )
}
