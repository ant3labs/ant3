use super::{local::LocalTool, runner::InputSource, *};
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
                    name: "bash".into(),
                    arguments: json!({"command":"test -f \"$ANT3_WORKSPACE/marker\" && pwd -P"}),
                },
                Call {
                    id: "file-check".into(),
                    name: "read".into(),
                    arguments: json!({"path":"marker"}),
                },
            ];
        } else {
            reply.text = MARKER.into();
        }
        Ok(reply)
    }
}

struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Run the native model → tool → model loop without a provider or external executor.
pub async fn check_harness(
    workspace: Option<&Path>,
) -> std::result::Result<PathBuf, Box<dyn std::error::Error + Send + Sync>> {
    use std::os::unix::fs::DirBuilderExt;

    let path = std::env::temp_dir().join(format!("{MARKER}-{}", uuid::Uuid::new_v4()));
    std::fs::DirBuilder::new().mode(0o700).create(&path)?;
    let scratch = Scratch(path);
    let cwd = workspace.unwrap_or(&scratch.0).canonicalize()?;
    if !cwd.is_dir() {
        return Err("the Harness shell check requires a directory".into());
    }
    std::fs::write(scratch.0.join("marker"), MARKER)?;

    let store = Store::open(&scratch.0.join("check.sqlite"))
        .map_err(|error| format!("could not initialize Harness storage: {}", error.1))?;
    let mut registry = Registry::default();
    registry.source(Arc::new(InputSource))?;
    registry.model("self-check", Arc::new(CheckModel))?;
    for name in ["bash", "read"] {
        registry.tool(Arc::new(LocalTool {
            name,
            store: store.clone(),
            workspace: scratch.0.clone(),
            shell_cwd: workspace.map(|_| cwd.clone()),
        }))?;
    }
    registry.task(AgentProfile {
        name: "agent".into(),
        instructions: String::new(),
        tools: vec!["bash".into(), "read".into()],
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
        ("bash", format!("{}\n", cwd.display())),
        ("read", MARKER.into()),
    ] {
        let output = report
            .observations
            .iter()
            .find(|item| item.call.name == name)
            .map(|item| &item.output.content);
        if !output
            .is_some_and(|output| output["exit_code"] == 0 && output["stdout"]["text"] == expected)
        {
            return Err(format!("built-in Harness {name} check failed: {output:?}").into());
        }
    }
    Ok(cwd)
}
