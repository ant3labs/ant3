use super::*;
use std::{
    path::{Path, PathBuf},
    process::Stdio,
    time::Instant,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    process::Command,
};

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

pub(super) const MAX_TASK: usize = 32_000;

pub(super) struct CodexTool {
    pub store: Store,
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
            .filter(|s| !s.trim().is_empty() && s.len() <= MAX_TASK)
            .ok_or_else(|| Error::new("invalid_codex_task"))?;
        let bridge = match self.memory.clone() {
            Some(memory) => Some(
                crate::colony_memory::Bridge::start(memory)
                    .await
                    .map_err(|_| Error::new("colony_memory_bridge_failed"))?,
            ),
            None => None,
        };
        let content = execute(
            &self.store,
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
    store: &Store,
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
            let server = bridge
                .stdio_server()
                .map_err(|_| fault(500, "colony_memory_bridge_failed"))?;
            command.args([
                "-c",
                &format!(
                    "mcp_servers.ant3_colony_environment.command={}",
                    server["command"]
                ),
                "-c",
                &format!(
                    "mcp_servers.ant3_colony_environment.args={}",
                    server["args"]
                ),
            ]);
        }
        let mut child = command
            .arg("-")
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
        let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
        let mut answer = None;
        let mut usage = None;
        let execution = uuid::Uuid::new_v4();
        while let Some(line) = lines
            .next_line()
            .await
            .map_err(|_| fault(502, "codex_cli_wait_failed"))?
        {
            if line.trim().is_empty() {
                continue;
            }
            let event: Value =
                serde_json::from_str(&line).map_err(|_| fault(502, "codex_cli_invalid_event"))?;
            let kind = event["type"].as_str().unwrap_or_default();
            let item = &event["item"];
            if let Some((kind, data)) = activity(kind, item, execution) {
                store.record(kind, run, data)?;
            }
            match kind {
                "item.completed" if item["type"] == "agent_message" => {
                    answer = item["text"].as_str().map(str::to_owned);
                }
                "turn.completed" => {
                    let u = &event["usage"];
                    usage = Some(
                        json!({"input":u["input_tokens"],"output":u["output_tokens"],"cached_input":u["cached_input_tokens"]}),
                    );
                }
                "turn.failed" => return Err(fault(502, "codex_cli_failed")),
                _ => {}
            }
        }
        let status = child
            .wait()
            .await
            .map_err(|_| fault(502, "codex_cli_wait_failed"))?;
        if !status.success() {
            return Err(fault(502, "codex_cli_failed"));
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

fn activity(kind: &str, item: &Value, execution: uuid::Uuid) -> Option<(&'static str, Value)> {
    if !matches!(kind, "item.started" | "item.updated" | "item.completed") {
        return None;
    }
    let completed = kind == "item.completed";
    let item_id = format!("{execution}/{}", item["id"].as_str()?);
    match item["type"].as_str()? {
        "agent_message" => Some((
            if completed {
                "execution.text_end"
            } else {
                "execution.text_snapshot"
            },
            json!({"generation":item_id,"text":item["text"].as_str()?}),
        )),
        "command_execution" if kind != "item.updated" => {
            let command = item["command"].as_str().and_then(display_command);
            Some((
                if completed {
                    "execution.command_completed"
                } else {
                    "execution.command_started"
                },
                json!({"command":command,"exit_code":item["exit_code"],"status":item["status"]}),
            ))
        }
        "todo_list" => {
            let steps = item["items"].as_array()?.iter().filter_map(|step| {
                Some(json!({"text":step["text"].as_str()?,"completed":step["completed"].as_bool()?}))
            }).collect::<Vec<_>>();
            Some(("execution.plan_updated", json!({"steps":steps})))
        }
        "file_change" if completed => {
            let paths = item["changes"]
                .as_array()?
                .iter()
                .filter_map(|change| change["path"].as_str())
                .collect::<Vec<_>>();
            Some((
                "execution.files_changed",
                json!({"paths":paths,"status":item["status"]}),
            ))
        }
        "mcp_tool_call" if kind != "item.updated" => Some((
            if completed {
                "execution.tool_completed"
            } else {
                "execution.tool_started"
            },
            json!({"data":{
                "name":item["tool"],
                "call":{"name":item["tool"]},
                "output":{"content":{"error": if item["status"] == "failed" { Some("tool_failed") } else { None }}}
            }}),
        )),
        "web_search" if kind != "item.updated" => Some((
            if completed {
                "execution.tool_completed"
            } else {
                "execution.tool_started"
            },
            json!({"data":{"name":"web.search","call":{"name":"web.search"}}}),
        )),
        _ => None,
    }
}

fn display_command(command: &str) -> Option<String> {
    let lower = command.to_ascii_lowercase();
    let sensitive = [
        "authorization",
        "bearer ",
        "token",
        "password",
        "passwd",
        "secret",
        "credential",
        "api-key",
        "api_key",
        "private key",
        "ghp_",
        "github_pat_",
        "sk-",
    ];
    if sensitive.iter().any(|marker| lower.contains(marker)) {
        return None;
    }
    let mut preview: String = command.chars().take(600).collect();
    if preview.len() < command.len() {
        preview.push('…');
    }
    Some(preview)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[tokio::test]
    async fn reports_cli_activity_before_the_process_exits() {
        let workspace = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        std::fs::create_dir(&workspace).unwrap();
        let executable = workspace.join("codex");
        std::fs::write(
            &executable,
            r#"#!/bin/sh
cat >/dev/null
printf '%s\n' '{"type":"item.started","item":{"id":"1","type":"command_execution","command":"git status --short"}}'
while [ ! -e continue ]; do sleep 0.05; done
printf '%s\n' '{"type":"item.completed","item":{"id":"1","type":"command_execution","command":"git status --short","exit_code":0}}'
printf '%s\n' '{"type":"item.completed","item":{"id":"2","type":"agent_message","text":"Done"}}'
"#,
        )
        .unwrap();
        std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o700)).unwrap();
        let store = Store::memory().unwrap();
        let mut operation = std::pin::pin!(execute(
            &store,
            &executable,
            &workspace,
            "test-run",
            "Check".into(),
            None,
            CancellationToken::new(),
        ));
        let observe = async {
            loop {
                let events = store.events(0).unwrap();
                if let Some(event) = events
                    .iter()
                    .find(|e| e["kind"] == "execution.command_started")
                {
                    break event["data"]["command"].clone();
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        };
        let command = tokio::select! {
            _ = &mut operation => panic!("CLI exited before its command was observed"),
            observed = tokio::time::timeout(Duration::from_secs(3), observe) => observed.unwrap(),
        };
        std::fs::write(workspace.join("continue"), "").unwrap();
        let result = tokio::time::timeout(Duration::from_secs(3), operation).await;
        std::fs::remove_dir_all(&workspace).unwrap();
        assert_eq!(command, "git status --short");
        assert_eq!(result.unwrap().unwrap()["output"], "Done");
        assert_eq!(
            display_command("curl -H 'Authorization: Bearer secret'"),
            None
        );
    }
}
