use super::*;
use std::{
    path::{Path, PathBuf},
    process::Stdio,
    time::Instant,
};
use tokio::{io::AsyncWriteExt, process::Command};

/// Finder launches with a short PATH. Also look in common user and package-manager locations.
pub async fn find_local_codex() -> Option<PathBuf> {
    let mut paths = std::env::var_os("PATH")
        .map(|path| std::env::split_paths(&path).collect::<Vec<_>>())
        .unwrap_or_default();
    if let Some(home) = std::env::home_dir() {
        paths.push(home.join(".local/bin"));
        paths.push(home.join(".bun/bin"));
    }
    #[cfg(target_os = "macos")]
    paths.extend(["/opt/homebrew/bin", "/usr/local/bin"].map(PathBuf::from));
    let executable = if cfg!(windows) { "codex.exe" } else { "codex" };
    let mut checked = Vec::new();
    for dir in paths.into_iter().filter(|dir| dir.is_absolute()) {
        let path = dir.join(executable);
        if !path.is_file() || checked.contains(&path) {
            continue;
        }
        checked.push(path.clone());
        let status = Command::new(&path)
            .args(["login", "status"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .status();
        if matches!(tokio::time::timeout(Duration::from_secs(3), status).await, Ok(Ok(status)) if status.success())
        {
            return Some(path);
        }
    }
    None
}

pub(super) struct LocalCodexModel {
    pub task_id: String,
    pub prompt: String,
    pub store: Store,
    pub run: String,
}

#[async_trait::async_trait]
impl Model for LocalCodexModel {
    fn metadata(&self) -> Value {
        json!({"provider": "local-codex"})
    }

    async fn complete(
        &self,
        input: ModelInput,
        live: &LiveOutput,
        cancel: CancellationToken,
    ) -> Result<ModelReply> {
        if cancel.is_cancelled() {
            return Err(Error::new("cancelled"));
        }
        let mut reply = ModelReply {
            text: String::new(),
            calls: Vec::new(),
            usage: None,
            reasoning: None,
            continuation: Value::Null,
        };
        let last_outcome = input
            .turns
            .iter()
            .rev()
            .take_while(|turn| !matches!(turn, Turn::User(_)))
            .find_map(|turn| match turn {
                Turn::Tools(observations) => observations.last(),
                _ => None,
            });
        let (name, arguments) = match last_outcome {
            None => ("platform.board.claim", json!({"task_id": self.task_id})),
            Some(step) => {
                let output = &step.output.content;
                if let Some(error) = output["error"].as_str() {
                    return Err(Error::new(error));
                }
                if step.call.name == "platform.board.claim" {
                    ("external.codex", json!({"task": self.prompt}))
                } else {
                    reply.text = output["output"]
                        .as_str()
                        .ok_or_else(|| Error::new("codex_cli_empty_result"))?
                        .into();
                    reply.usage = serde_json::from_value(output["usage"].clone()).ok();
                    if let Some(root) = self
                        .store
                        .run_energy_root(&self.run)
                        .map_err(|e| Error::new(e.1))?
                    {
                        let cost = match &reply.usage {
                            Some(usage) => ant3_platform::energy::usage_cost(
                                usage.input,
                                usage.output,
                                usage.cached_input,
                            ),
                            None => {
                                self.store
                                    .settings_config()
                                    .map_err(|e| Error::new(e.1))?
                                    .energy
                                    .unknown_cost
                            }
                        };
                        self.store
                            .charge_turn(&root, &self.run, cost)
                            .map_err(|e| Error::new(e.1))?;
                    }
                    live.text(&reply.text);
                    return Ok(reply);
                }
            }
        };
        reply.calls.push(Call {
            id: uuid::Uuid::new_v4().to_string(),
            name: name.into(),
            arguments,
        });
        Ok(reply)
    }
}

pub(super) struct CodexTool {
    pub workspace: std::path::PathBuf,
    pub run: String,
    pub executable: PathBuf,
    pub memory: Option<crate::colony_memory::Memory>,
}

#[async_trait::async_trait]
impl Tool for CodexTool {
    fn spec(&self) -> ToolSpec {
        ant3_platform::organization::codex_spec()
    }
    async fn execute(
        &self,
        _: &Context,
        args: Value,
        cancel: CancellationToken,
    ) -> Result<ToolOutput> {
        let task = args["task"]
            .as_str()
            .filter(|s| !s.trim().is_empty() && s.len() <= 32000)
            .ok_or_else(|| Error::new("invalid_codex_task"))?;
        let bridge = match self.memory.clone() {
            Some(memory) => Some(crate::colony_memory::Bridge::start(memory).await
                .map_err(|_| Error::new("colony_memory_bridge_failed"))?),
            None => None,
        };
        let content = execute(
            &self.executable,
            &self.workspace,
            &self.run,
            task.into(),
            bridge.as_ref(),
            cancel,
        )
        .await
        .map_err(|e| Error::new(e.1))?;
        Ok(ToolOutput {
            content,
            changed: true,
        })
    }
}

async fn execute(
    executable: &Path,
    workspace: &Path,
    run: &str,
    prompt: String,
    bridge: Option<&crate::colony_memory::Bridge>,
    cancel: CancellationToken,
) -> PResult<Value> {
    std::fs::create_dir_all(workspace).map_err(|_| fault(500, "workspace_io_error"))?;
    let started = Instant::now();
    let operation = async {
        let mut command = Command::new(executable);
        command.args([
                "exec",
                "--ephemeral",
                "--skip-git-repo-check",
                "--json",
                "--sandbox",
                "workspace-write",
                "--enable",
                "skip_host_skill_discovery",
                "-c",
                "approval_policy=\"never\"",
            ]);
        if let Some(bridge) = bridge {
            let server = bridge.stdio_server()
                .map_err(|_| fault(500, "colony_memory_bridge_failed"))?;
            command.args([
                "-c",
                &format!("mcp_servers.ant3_colony_environment.command={}", server["command"]),
                "-c",
                &format!("mcp_servers.ant3_colony_environment.args={}", server["args"]),
            ]);
        }
        let mut child = command.arg("-")
            .current_dir(workspace)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .map_err(|_| fault(503, "codex_cli_spawn_failed"))?;
        let mut stdin = child.stdin.take().unwrap();
        stdin
            .write_all(prompt.as_bytes())
            .await
            .map_err(|_| fault(502, "codex_cli_input_failed"))?;
        drop(stdin);
        let result = child
            .wait_with_output()
            .await
            .map_err(|_| fault(502, "codex_cli_wait_failed"))?;
        if !result.status.success() {
            return Err(fault(502, "codex_cli_failed"));
        }
        let mut answer = None;
        let mut usage = None;
        for line in result
            .stdout
            .split(|&c| c == b'\n')
            .filter(|s| !s.is_empty())
        {
            let event: Value =
                serde_json::from_slice(line).map_err(|_| fault(502, "codex_cli_invalid_event"))?;
            match event["type"].as_str() {
                Some("item.completed") if event["item"]["type"] == "agent_message" => {
                    answer = event["item"]["text"].as_str().map(str::to_owned);
                }
                Some("turn.completed") => {
                    let u = &event["usage"];
                    usage = Some(
                        json!({"input":u["input_tokens"],"output":u["output_tokens"],"cached_input":u["cached_input_tokens"]}),
                    );
                }
                Some("turn.failed") => return Err(fault(502, "codex_cli_failed")),
                _ => {}
            }
        }
        let output = answer
            .filter(|s| !s.trim().is_empty())
            .ok_or_else(|| fault(502, "codex_cli_empty_result"))?;
        Ok(
            json!({"run_id":run,"output":output,"observations":[],"usage":usage,"execution_ms":started.elapsed().as_millis()}),
        )
    };
    tokio::select! {
        biased;
        _ = cancel.cancelled() => Err(fault(409,"cancelled")),
        result = tokio::time::timeout(Duration::from_secs(600), operation) => result.unwrap_or_else(|_| Err(fault(504,"codex_cli_timeout"))),
    }
}
