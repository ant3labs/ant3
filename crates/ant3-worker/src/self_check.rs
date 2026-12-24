use super::{runner::InputSource, *};
use std::path::{Path, PathBuf};

const MARKER: &str = "ant3-harness-check";

struct CheckModel;

#[async_trait::async_trait]
impl Model for CheckModel {
    async fn complete(
        &self,
        input: ModelInput,
        _: &LiveOutput,
        _: CancellationToken,
    ) -> Result<ModelReply> {
        let mut reply = ModelReply {
            text: String::new(),
            calls: Vec::new(),
            usage: None,
            continuation: Value::Null,
            reasoning: None,
        };
        if !matches!(input.turns.last(), Some(Turn::Tools(_))) {
            reply.calls = vec![
                Call {
                    id: "shell-check".into(),
                    name: "shell.run".into(),
                    #[cfg(windows)]
                    arguments: json!({"command":"if (!(Test-Path -LiteralPath (Join-Path $env:ANT3_WORKSPACE marker))) { exit 1 }; [Console]::WriteLine((Get-Location).Path)"}),
                    #[cfg(unix)]
                    arguments: json!({"command":"test -f \"$ANT3_WORKSPACE/marker\" && pwd -P"}),
                },
                Call {
                    id: "file-check".into(),
                    name: "file.read".into(),
                    arguments: json!({"path":"marker"}),
                },
            ];
        } else {
            reply.text = MARKER.into();
        }
        Ok(reply)
    }
}

struct TemporaryDirectory(PathBuf);

impl Drop for TemporaryDirectory {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Run the native model → tool → model loop without a provider or external executor.
pub async fn check_harness(
    store: Host,
    workspace: Option<&Path>,
) -> std::result::Result<PathBuf, Box<dyn std::error::Error + Send + Sync>> {
    #[cfg(unix)]
    use std::os::unix::fs::DirBuilderExt;

    let path = std::env::temp_dir().join(format!("{MARKER}-{}", uuid::Uuid::new_v4()));
    let mut builder = std::fs::DirBuilder::new();
    #[cfg(unix)]
    builder.mode(0o700);
    builder.create(&path)?;
    let temporary_directory = TemporaryDirectory(path);
    let cwd = workspace.unwrap_or(&temporary_directory.0).canonicalize()?;
    if !cwd.is_dir() {
        return Err("the Harness shell check requires a directory".into());
    }
    std::fs::write(temporary_directory.0.join("marker"), MARKER)?;

    let mut registry = Registry::default();
    registry.source(Arc::new(InputSource))?;
    registry.model("self-check", Arc::new(CheckModel))?;
    let mut plugin_host = ant3_plugin_host::PluginHost::default();
    for tool in crate::tool_assembly::local_tools(
        &mut plugin_host,
        &store,
        "self-check",
        temporary_directory.0.clone(),
        workspace.map(|_| cwd.clone()),
        |name| matches!(name, "shell.run" | "file.read"),
    )
    .map_err(|e| Error::new(e.1))?
    {
        registry.tool(tool)?;
    }
    registry.task(AgentProfile {
        name: "agent".into(),
        instructions: String::new(),
        tools: vec!["shell.run".into(), "file.read".into()],
        required_tool: None,
        skills: vec![],
    })?;
    let report = Ant::new(
        registry,
        Limits {
            rounds: 3,
            tool_calls: 2,
            timeout: Duration::from_secs(10),
        },
    )
    .run_session(
        &store,
        "self-check",
        InboundEvent {
            source: "platform".into(),
            id: "self-check".into(),
            payload: json!({"text":MARKER}),
        },
        "self-check",
        CancellationToken::new(),
    )
    .await?;
    if let Some(error) = report.error {
        return Err(error.into());
    }
    for (name, expected) in [
        ("shell.run", format!("{}\n", cwd.display())),
        ("file.read", MARKER.into()),
    ] {
        let output = report
            .observations
            .iter()
            .find(|item| item.call.name == name)
            .map(|item| &item.output.content);
        if !output.is_some_and(|output| {
            output["exit_code"] == 0
                && match (cfg!(windows), name) {
                    (true, "shell.run") => {
                        output["stdout"]["text"]
                            .as_str()
                            .and_then(|s| Path::new(s.trim_end()).canonicalize().ok())
                            .as_ref()
                            == Some(&cwd)
                    }
                    _ => output["stdout"]["text"] == expected,
                }
        }) {
            return Err(format!("built-in Harness {name} check failed: {output:?}").into());
        }
    }
    Ok(cwd)
}
