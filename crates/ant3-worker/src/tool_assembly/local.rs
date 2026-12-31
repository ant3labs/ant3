//! Filesystem, Shell and portable temporary workspace tool assembly.
use crate::*;
use std::path::PathBuf;

pub(crate) fn local_tools(
    plugin_host: &mut ant3_plugin_host::PluginHost,
    store: &Host,
    run: &str,
    root: PathBuf,
    shell_cwd: Option<PathBuf>,
    allows: impl Fn(&str) -> bool,
) -> PResult<Vec<Arc<dyn Tool>>> {
    let mut tools = Vec::new();
    let plugins = store.plugin_states()?;
    for plugin in super::factories::local_plugins(store, run, root, shell_cwd, &plugins)? {
        tools.extend(super::grants::register_tools(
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
pub struct TemporaryWorkspace {
    _dir: tempfile::TempDir,
    tools: Vec<Arc<dyn Tool>>,
    _host: ant3_plugin_host::PluginHost,
    store: Host,
}

impl TemporaryWorkspace {
    pub const FILE_LIMIT: usize = ant3_workspace::TEMPORARY_WORKSPACE_FILE_LIMIT;
    pub fn enabled(store: &Host) -> bool {
        store.workshop_permissions(ExecutionRole::Worker).is_ok_and(|p| {
            p.mode == Some(permissions::ApprovalMode::FullAccess)
                && p.allows("shell.run")
                && p.allows("file.write")
        })
    }
    pub fn new(store: &Host, run: &str, required: &[String], publish: bool) -> Result<Self> {
        let workspace_enabled = store
            .plugin_states()
            .is_ok_and(|states| states.get("ant3-workspace").copied().unwrap_or(true));
        if !workspace_enabled
            || !Self::enabled(store)
            || !store.portable_tools(required)
            || required.is_empty()
        {
            return Err(Error::new("workspace_denied").before_execution(ToolRetry::DoNotRetry));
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
            |name| required.iter().any(|n| n == name),
        )
        .map_err(|e| Error::new(e.1))?;
        if publish || required.iter().any(|name| name == "workspace.file.list") {
            tools.extend(
                super::grants::register_tools(
                    &mut plugin_host,
                    run,
                    super::factories::temporary_workspace_plugin(store, run, dir.path().to_owned()),
                    |name| {
                        (publish && name == "workspace.temporary.publish")
                            || required.iter().any(|required| required == name)
                    },
                )
                .map_err(|e| Error::new(e.1))?,
            );
        }
        Ok(Self {
            _dir: dir,
            tools,
            _host: plugin_host,
            store: store.clone(),
        })
    }
    pub fn specs(&self) -> Vec<ToolSpec> {
        self.tools.iter().map(|tool| {
            let mut spec = tool.spec();
            if spec.name == "shell.run" {
                if let Some(properties) = spec.parameters["properties"].as_object_mut() {
                    properties.remove("background");
                }
                spec.description = "Run a foreground shell command in this temporary workspace. Inspect exit_code, stdout and stderr.".into();
            }
            spec
        }).collect()
    }
    pub async fn run(
        &self,
        run: &str,
        call: &Call,
        cancel: CancellationToken,
        progress: &ToolProgress,
    ) -> Result<ToolOutput> {
        let tool = self
            .tools
            .iter()
            .find(|t| t.spec().name == call.name)
            .ok_or_else(|| Error::new("tool_denied").before_execution(ToolRetry::DoNotRetry))?;
        if !Self::enabled(&self.store)
            || call.arguments.get("workdir").is_some()
            || cancel.is_cancelled()
        {
            return Err(Error::new("workspace_denied").before_execution(ToolRetry::DoNotRetry));
        }
        if call.name == "shell.run" && call.arguments.get("background").is_some() {
            return Err(Error::new("invalid_arguments")
                .explain("This temporary workspace only supports foreground commands.", json!({"field":"background"}))
                .before_execution(ToolRetry::CorrectArguments));
        }
        let ctx = Context {
            run_id: run.into(),
            source: "workshop".into(),
            event_id: run.into(),
            call_id: call.id.clone(),
            task: String::new(),
            original_text: String::new(),
            metadata: Value::Null,
        };
        tool.execute_with_progress(&ctx, call.arguments.clone(), cancel, progress)
            .await
    }
}
