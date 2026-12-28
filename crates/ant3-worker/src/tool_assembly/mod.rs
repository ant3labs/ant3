//! Worker owns tool selection and assembly for each approved Run.
//! The Plugin Host supplies registration, lifecycle and capability authorization.
mod context;
mod factories;
mod grants;
mod hosts;
mod interaction;
mod local;

pub use context::STDIO_FLAG;
pub(crate) use context::{ContextHost, ContextTools};
pub(crate) use grants::RunToolPolicy;
pub(crate) use hosts::{ToolHost, workdir};
pub(crate) use interaction::Frames;
pub use interaction::file_runtime_available;
pub use local::TemporaryWorkspace;
pub(crate) use local::local_tools;

use crate::{Host, recovery::core_error};
use ant3::{Registry, Tool};
use ant3_plugin_api::Plugin;
use ant3_plugin_host::PluginHost;
use ant3_storage::error::PResult;
use serde_json::Value;
use std::{collections::BTreeMap, path::PathBuf, sync::Arc};

const INITIAL_WORK_TOOLS: &[&str] = &[
    "file.read",
    "file.write",
    "file.edit",
    "shell.run",
    "file.find",
    "file.grep",
];

/// Inspect the same plugin factories as native Run assembly. No capability is
/// started or authorized here; routing and settings consume their descriptions.
pub fn native_work_tool_specs(store: &Host) -> PResult<Vec<ant3::ToolSpec>> {
    let states = store.plugin_states()?;
    let run = "tool-catalog";
    let mut plugins: Vec<Arc<dyn Plugin>> = Vec::new();
    if states.get("ant3-workspace").copied().unwrap_or(true) {
        plugins.push(factories::run_plugin("ant3-workspace", store, run)?);
    }
    if let Ok(root) = store.workspace_root() {
        if states.get("ant3-session").copied().unwrap_or(true) {
            plugins.push(factories::run_plugin("ant3-session", store, run)?);
        }
        let research = ant3_search::RunResearch::default();
        if states.get("ant3-search").copied().unwrap_or(true) {
            plugins.push(Arc::new(factories::search_plugin(store, run, &research)));
        }
        plugins.extend(
            factories::local_plugins(store, run, root.clone(), None, &states)?
                .into_iter()
                .map(|plugin| Arc::new(plugin) as Arc<dyn Plugin>),
        );
        plugins.extend(
            factories::interaction_plugins(Frames::default(), store, run, root, research, &states)?
                .into_iter()
                .map(|plugin| Arc::new(plugin) as Arc<dyn Plugin>),
        );
    }
    let selection = ContextTools::for_run(store, true, true, false, false, |_| true);
    plugins.extend(
        factories::context_plugins(store, run, selection)
            .into_iter()
            .map(|plugin| Arc::new(plugin) as Arc<dyn Plugin>),
    );
    if states.get("ant3-automation").copied().unwrap_or(true) {
        plugins.push(factories::run_plugin("ant3-automation", store, run)?);
    }
    let mut specs = plugins
        .into_iter()
        .flat_map(|plugin| plugin.capabilities())
        .map(grants::tool)
        .map(|tool| tool.spec())
        .filter(|spec| {
            !matches!(
                spec.name.as_str(),
                ant3_session::ASK_TOOL | ant3_session::WAIT_TOOL
            )
        })
        .collect::<Vec<_>>();
    specs.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(specs)
}

pub(crate) struct RunToolAssembly<'a> {
    pub store: &'a Host,
    pub run: &'a str,
    pub policy: RunToolPolicy<'a>,
    pub context: ContextTools,
    pub workspace: Option<PathBuf>,
    pub frames: Frames,
    pub mcp_plugins: Vec<Arc<dyn Plugin>>,
}

/// The final catalog for the Harness profile and its execution event.
/// Ask/wait are runtime transitions and are tracked separately from ordinary tools.
pub(crate) struct ToolSet {
    pub names: Vec<String>,
    pub initial: Vec<String>,
    pub skills: Vec<String>,
    pub interactive: bool,
    pub available: Vec<String>,
    pub effective: Value,
}

impl RunToolAssembly<'_> {
    pub(crate) fn register(
        self,
        host: &mut PluginHost,
        registry: &mut Registry,
    ) -> PResult<ToolSet> {
        let Self {
            store,
            run,
            policy,
            context,
            workspace,
            frames,
            mcp_plugins,
        } = self;
        let states: BTreeMap<String, bool> = store.plugin_states()?;
        let enabled = |id: &str| states.get(id).copied().unwrap_or(true);
        let allows = |name: &str| policy.allows(name);
        let core_tools = if policy.direct() {
            Vec::new()
        } else {
            grants::register_run_tools(host, run, store, "ant3-core", |name| {
                policy.core_allows(store, name)
            })?
        };
        let interactive = policy.interactive() && enabled("ant3-session");
        let mut names = Vec::new();
        if policy.audit {
            for tool in core_tools {
                register_tool(registry, &mut names, tool)?;
            }
        } else {
            let guard = |tool, allow_handoff, require_claim| {
                policy.guard(store, run, context, tool, allow_handoff, require_claim)
            };
            let scope = |tool, allow_handoff| guard(tool, allow_handoff, policy.board);
            let work = |tool| scope(tool, false);
            for tool in context.native_tools(host, store, run)? {
                register_tool(registry, &mut names, work(tool))?;
            }
            // Keep runtime transitions in the Registry, outside the ordinary catalog.
            if enabled("ant3-session") {
                for tool in
                    grants::register_run_tools(
                        host,
                        run,
                        store,
                        "ant3-session",
                        |name| match name {
                            ant3_session::ASK_TOOL | ant3_session::WAIT_TOOL => interactive,
                            _ => workspace.is_some() && allows(name),
                        },
                    )?
                {
                    let name = tool.spec().name;
                    if matches!(
                        name.as_str(),
                        ant3_session::ASK_TOOL | ant3_session::WAIT_TOOL
                    ) {
                        registry.tool(tool).map_err(core_error)?;
                    } else {
                        register_tool(registry, &mut names, work(tool))?;
                    }
                }
            }
            if let Some(root) = workspace {
                for tool in interaction::tools(host, store, run, root.clone(), frames, allows)? {
                    register_tool(registry, &mut names, work(tool))?;
                }
                for plugin in mcp_plugins {
                    for tool in grants::register_plugin_tools(host, run, plugin, allows)? {
                        register_tool(registry, &mut names, work(tool))?;
                    }
                }
                for tool in local::local_tools(
                    host,
                    store,
                    run,
                    root,
                    store
                        .shell_cwd()
                        .as_deref()
                        .map(std::path::Path::to_path_buf),
                    allows,
                )? {
                    let name = tool.spec().name;
                    let allow_handoff = policy.queen()
                        && matches!(name.as_str(), "file.read" | "file.write" | "file.edit");
                    register_tool(registry, &mut names, scope(tool, allow_handoff))?;
                }
            }
            for tool in core_tools {
                let tool = if tool.spec().name == "core.message.send" {
                    guard(tool, false, false)
                } else {
                    tool
                };
                register_tool(registry, &mut names, tool)?;
            }
            if policy.root && enabled("ant3-automation") {
                for tool in
                    grants::register_run_tools(host, run, store, "ant3-automation", |name| {
                        policy.automation_allows(name)
                    })?
                {
                    register_tool(registry, &mut names, work(tool))?;
                }
            }
            for skill in store.user_skills(policy.configuration)? {
                registry.skill(skill).map_err(core_error)?;
            }
            if enabled("ant3-workspace") {
                for tool in grants::register_run_tools(host, run, store, "ant3-workspace", allows)?
                {
                    register_tool(registry, &mut names, guard(tool, false, false))?;
                }
            }
        }
        if !policy.audit {
            // Present general execution and read-only discovery first.
            // Preserve registration order for the remaining capabilities.
            names.sort_by_key(|name| {
                INITIAL_WORK_TOOLS
                    .iter()
                    .position(|entry| *entry == name.as_str())
                    .unwrap_or(INITIAL_WORK_TOOLS.len())
            });
        }
        names.extend(
            crate::harness::register(
                registry,
                policy.configuration,
                policy.kind,
                policy.board && !policy.solo && !policy.queen(),
                policy.audit,
                &states,
            )
            .map_err(core_error)?,
        );
        let skills = registry.skill_names();
        // Start ordinary work with authorized general-purpose tools.
        // Specialized capabilities remain available through gradual loading.
        let initial = names
            .iter()
            .filter(|name| {
                policy.audit
                    || INITIAL_WORK_TOOLS.contains(&name.as_str())
                    || policy.board
                        && !policy.solo
                        && matches!(
                            name.as_str(),
                            "core.board.list"
                                | "core.board.result"
                                | "core.board.split"
                                | "core.swarm.manage"
                        )
            })
            .cloned()
            .collect();
        let mut available = names.clone();
        if !names.is_empty() {
            available.push("tool_load".into());
        }
        if !skills.is_empty() {
            available.push("skill_load".into());
        }
        if interactive {
            available.extend([
                ant3_session::ASK_TOOL.into(),
                ant3_session::WAIT_TOOL.into(),
            ]);
        }
        let effective = grants::effective_permissions(&names, policy.permissions.approval_mode());
        Ok(ToolSet {
            names,
            initial,
            skills,
            interactive,
            available,
            effective,
        })
    }
}

fn register_tool(
    registry: &mut Registry,
    names: &mut Vec<String>,
    tool: Arc<dyn Tool>,
) -> PResult<()> {
    names.push(tool.spec().name);
    registry.tool(tool).map_err(core_error)
}
