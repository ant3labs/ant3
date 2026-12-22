//! Run-scoped host assembly and scratch workspace lifetime.
use super::*;
use std::path::PathBuf;

pub(super) fn local_tools(
    plugin_host: &mut ant3_plugin_host::PluginHost,
    store: &Store,
    run: &str,
    root: PathBuf,
    shell_cwd: Option<PathBuf>,
    allows: impl Fn(&str) -> bool,
) -> PResult<Vec<Arc<dyn Tool>>> {
    let host = Arc::new(super::tool_hosts::ToolHost {
        store: store.clone(),
        run: run.into(),
    });
    let mut tools = Vec::new();
    for plugin in [
        ant3_filesystem::plugin(host.clone(), root.clone()),
        ant3_shell::plugin(host, run, root, shell_cwd),
    ] {
        tools.extend(super::plugins::register_tools(
            plugin_host,
            run,
            plugin,
            &allows,
        )?);
    }
    Ok(tools)
}

/// A fresh working directory, not an OS sandbox. Only trusted, full-access
/// workshop members may run these tools. Never inherit the daemon project cwd.
pub struct Scratch {
    _dir: tempfile::TempDir,
    tools: Vec<Arc<dyn Tool>>,
    _host: ant3_plugin_host::PluginHost,
    store: Store,
}

impl Scratch {
    pub const FILE_LIMIT: usize = ant3_workspace::SCRATCH_FILE_LIMIT;
    pub fn enabled(store: &Store) -> bool {
        store.workshop_permissions(AntKind::Worker).is_ok_and(|p| {
            p.mode == Some(permissions::ApprovalMode::FullAccess)
                && p.allows("bash")
                && p.allows("write")
        })
    }
    pub fn new(store: &Store, run: &str, required: &[String]) -> Result<Self> {
        if !Self::enabled(store)
            || !ant3_core::protocol::board::portable_tools(required)
            || required.is_empty()
        {
            return Err(Error::new("workspace_denied"));
        }
        let dir = tempfile::Builder::new()
            .prefix("ant3-run-")
            .tempdir()
            .map_err(|_| Error::new("workspace_unavailable"))?;
        let mut plugin_host = ant3_plugin_host::PluginHost::default();
        let mut tools = local_tools(
            &mut plugin_host,
            store,
            run,
            dir.path().to_owned(),
            None,
            |name| {
                required.iter().any(|n| n == name)
                    && matches!(name, "read" | "write" | "edit" | "bash")
            },
        )
        .map_err(|e| Error::new(e.1))?;
        let host = Arc::new(super::tool_hosts::ToolHost {
            store: store.clone(),
            run: run.into(),
        });
        tools.extend(
            super::plugins::register_tools(
                &mut plugin_host,
                run,
                ant3_workspace::scratch_plugin(host, dir.path().to_owned()),
                |name| name == "publish_file",
            )
            .map_err(|e| Error::new(e.1))?,
        );
        Ok(Self {
            _dir: dir,
            tools,
            _host: plugin_host,
            store: store.clone(),
        })
    }
    pub fn specs(&self) -> Vec<ToolSpec> {
        self.tools.iter().map(|tool| tool.spec()).collect()
    }
    pub async fn run(
        &self,
        run: &str,
        call: &Call,
        cancel: CancellationToken,
    ) -> Result<ToolOutput> {
        let tool = self
            .tools
            .iter()
            .find(|t| t.spec().name == call.name)
            .ok_or_else(|| Error::new("tool_denied"))?;
        if !Self::enabled(&self.store)
            || call.arguments.get("workdir").is_some()
            || cancel.is_cancelled()
        {
            return Err(Error::new("workspace_denied"));
        }
        let ctx = Context {
            run_id: run.into(),
            source: "workshop".into(),
            event_id: call.id.clone(),
            task: String::new(),
            original_text: String::new(),
            metadata: Value::Null,
        };
        tool.execute(&ctx, call.arguments.clone(), cancel).await
    }
}
