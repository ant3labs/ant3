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
pub use local::Scratch;
pub(crate) use local::local_tools;

use crate::{Host, recovery::core_error};
use ant3::{Registry, Tool};
use ant3_plugin_host::PluginHost;
use ant3_storage::error::PResult;
use serde_json::Value;
use std::{path::PathBuf, sync::Arc};

pub(crate) struct RunToolAssembly<'a> {
    pub store: &'a Host,
    pub run: &'a str,
    pub policy: RunToolPolicy<'a>,
    pub context: ContextTools,
    pub workspace: Option<PathBuf>,
    pub frames: Frames,
}

/// The final catalog for the Harness profile and its execution event.
/// Ask/wait are runtime transitions and are tracked separately from ordinary tools.
pub(crate) struct ToolSet {
    pub names: Vec<String>,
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
        } = self;
        let allows = |name: &str| policy.allows(name);
        let core_tools = if policy.direct() {
            Vec::new()
        } else {
            grants::register_run_tools(host, run, store, "ant3-core", |name| {
                policy.core_allows(name)
            })?
        };
        let interactive = policy.interactive();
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
            for tool in
                grants::register_run_tools(host, run, store, "ant3-session", |name| match name {
                    ant3_session::ASK_TOOL | ant3_session::WAIT_TOOL => interactive,
                    _ => workspace.is_some() && allows(name),
                })?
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
            if let Some(root) = workspace {
                for tool in interaction::tools(host, store, run, root.clone(), frames, allows)? {
                    register_tool(registry, &mut names, work(tool))?;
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
                    let allow_handoff =
                        policy.queen() && matches!(name.as_str(), "file.read" | "file.write" | "file.edit");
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
            if policy.root {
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
            for tool in grants::register_run_tools(host, run, store, "ant3-workspace", allows)? {
                register_tool(registry, &mut names, guard(tool, false, false))?;
            }
        }
        if !policy.audit {
            // Keep the authorized catalog order used by the native Harness.
            names.sort_by_key(|name| match name.as_str() {
                "web.read" | "web.search" => 0,
                "file.read" | "file.find" | "file.grep" | "shell.run" => 1,
                _ => 2,
            });
        }
        names.extend(
            crate::harness::register(
                registry,
                policy.configuration,
                policy.kind,
                policy.board && !policy.solo && !policy.queen(),
                policy.audit,
            )
            .map_err(core_error)?,
        );
        let skills = registry.skill_names();
        let mut available = names.clone();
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
