use super::*;
use crate::limits::{
    COMMAND_IDLE_SECONDS, COMMAND_MAX_SECONDS, COMMAND_OUTPUT_BYTES as OUTPUT_LIMIT,
    COMMAND_TIMEOUT_SECONDS,
};
use std::process::Stdio;
use tokio::time::Instant;

pub(super) struct Bash {
    pub host: Arc<dyn ShellHost>,
    pub workspace: PathBuf,
    pub shell_cwd: Option<PathBuf>,
    pub sessions: Arc<crate::sessions::Sessions>,
}

#[derive(Default)]
struct Capture {
    head: Vec<u8>,
    tail: std::collections::VecDeque<u8>,
    total: usize,
    eof: bool,
}

impl Capture {
    fn push(&mut self, bytes: &[u8], limit: usize) {
        self.eof = bytes.is_empty();
        self.total += bytes.len();
        let head_limit = limit / 4;
        let keep = bytes.len().min(head_limit - self.head.len());
        self.head.extend_from_slice(&bytes[..keep]);
        self.tail.extend(&bytes[keep..]);
        self.tail
            .drain(..self.tail.len().saturating_sub(limit - head_limit));
    }

    fn finish(self) -> Value {
        let Self {
            mut head,
            mut tail,
            total,
            ..
        } = self;
        let (text, omitted) = if total == head.len() + tail.len() {
            head.extend(tail);
            (String::from_utf8_lossy(&head).into_owned(), 0)
        } else {
            let head = &head[..super::complete_utf8_len(&head)];
            let tail = tail.make_contiguous();
            let start = tail
                .iter()
                .take(3)
                .take_while(|b| **b & 0xc0 == 0x80)
                .count();
            let tail = &tail[start..];
            let omitted = total - head.len() - tail.len();
            let text = format!(
                "{}\n... [{omitted} bytes omitted] ...\n{}",
                String::from_utf8_lossy(head),
                String::from_utf8_lossy(tail)
            );
            (text, omitted)
        };
        json!({"text":text,"truncated":omitted>0,"bytes":total,"omitted_bytes":omitted})
    }
}

struct CommandBudget {
    idle: Duration,
    total: Duration,
}

impl CommandBudget {
    fn from_args(args: &Value) -> Result<Self> {
        if let Some(value) = args.get("timeout_seconds") {
            let seconds = value
                .as_u64()
                .filter(|n| (1..=COMMAND_MAX_SECONDS).contains(n))
                .ok_or_else(|| {
                    Error::new("invalid_arguments")
                        .before_execution(ToolRetry::CorrectArguments)
                        .explain(
                            "timeout_seconds must be in the tool's supported range.",
                            json!({"field":"timeout_seconds"}),
                        )
                })?;
            let total = Duration::from_secs(seconds);
            return Ok(Self { idle: total, total });
        }
        Ok(Self {
            idle: Duration::from_secs(COMMAND_IDLE_SECONDS),
            total: Duration::from_secs(COMMAND_TIMEOUT_SECONDS),
        })
    }

    async fn collect(
        self,
        (mut child, group): (tokio::process::Child, crate::process::Group),
        progress: &ToolProgress,
        cancel: CancellationToken,
        limit: usize,
    ) -> Result<Value> {
        let mut stdout = child.stdout.take().unwrap();
        let mut stderr = child.stderr.take().unwrap();
        let (mut out, mut err) = (Capture::default(), Capture::default());
        let (mut out_buf, mut err_buf) = ([0; 4096], [0; 4096]);
        let started = Instant::now();
        let deadline = started + self.total;
        let mut quiet = started + self.idle;
        let mut status: Option<std::process::ExitStatus> = None;
        let io = |_| Error::new("local_tool_io_failed");
        // A descendant can keep the pipes open after the shell has exited.
        // Only actual bytes reset the idle clock. Always bound the entire group.
        loop {
            if let Some(exit) = status
                && out.eof
                && err.eof
            {
                return Ok(json!({"exit_code":exit.code(),"success":exit.success(),
                    "stdout":out.finish(),"stderr":err.finish()}));
            }
            if Instant::now() >= quiet.min(deadline) {
                break;
            }
            let (stream, bytes) = tokio::select! {
                _ = cancel.cancelled() => return Err(Error::new("cancelled")),
                _ = tokio::time::sleep_until(quiet.min(deadline)) => break,
                result = child.wait(), if status.is_none() => {
                    status = Some(result.map_err(io)?);
                    continue;
                }
                n = stdout.read(&mut out_buf), if !out.eof => (&mut out, &out_buf[..n.map_err(io)?]),
                n = stderr.read(&mut err_buf), if !err.eof => (&mut err, &err_buf[..n.map_err(io)?]),
            };
            if !bytes.is_empty() {
                quiet = Instant::now() + self.idle;
                progress.record_output(bytes.len());
            }
            stream.push(bytes, limit);
        }
        drop(group);
        if status.is_none() {
            let _ = tokio::time::timeout(Duration::from_secs(2), child.wait()).await;
        }
        Ok(
            json!({"error":"command_timeout","success":false,"exit_code":null,
            "reason":if quiet < deadline { "idle" } else { "deadline" },
            "elapsed_ms":started.elapsed().as_millis() as u64,
            "outcome_unknown":true,"stdout":out.finish(),"stderr":err.finish(),
            "message":"Command timed out. Check partial effects before retrying. Fix stalled commands or set background=true for long commands."}),
        )
    }
}

#[async_trait::async_trait]
impl Tool for Bash {
    fn spec(&self) -> ToolSpec {
        let description = match &self.shell_cwd {
            Some(cwd) => format!(
                "Run a noninteractive Bash command starting in {}. Use \"$ANT3_WORKSPACE\" for instance files, including task attachments. Inspect exit_code, stdout and stderr.",
                cwd.display()
            ),
            _ => {
                "Run a Bash command in the workspace. Inspect exit_code, stdout and stderr.".into()
            }
        };
        #[cfg(windows)]
        let description = description
            .replace("Bash", "Windows PowerShell")
            .replace("$ANT3_WORKSPACE", "$env:ANT3_WORKSPACE");
        let description = format!("{description} Set background=true to start a long command and receive command_id. Once started, use read_output to inspect it.");
        ToolSpec {
            name: "shell.run".into(),
            description,
            mutates: true,
            parameters: json!({"type":"object","properties":{"command":{"type":"string","minLength":1},
                "background":{"type":"boolean","description":"Start a background command. Omit the synchronous output and timeout arguments."},
                "timeout_seconds":{"type":"integer","minimum":1,"maximum":COMMAND_MAX_SECONDS,
                    "description":format!("Override both limits with a fixed deadline in seconds. Default: stop after {COMMAND_IDLE_SECONDS}s without output or {COMMAND_TIMEOUT_SECONDS}s total. Use background=true for longer jobs.")},
                "max_output_bytes":{"type":"integer","minimum":1024,"maximum":OUTPUT_LIMIT,
                    "description":"Per stream, default 16384. Longer output retains the start and final diagnostics. Narrow commands when truncated."}
            },"required":["command"],"additionalProperties":false}),
        }
    }
    fn parallel_safe(&self) -> bool {
        false
    }
    async fn execute(
        &self,
        context: &Context,
        args: Value,
        cancel: CancellationToken,
    ) -> Result<ToolOutput> {
        self.execute_with_progress(context, args, cancel, &ToolProgress::default())
            .await
    }
    async fn execute_with_progress(
        &self,
        context: &Context,
        args: Value,
        cancel: CancellationToken,
        progress: &ToolProgress,
    ) -> Result<ToolOutput> {
        progress.preparing_command();
        let directory = self
            .host
            .workdir(&args)
            .map_err(|error| error.before_execution(ToolRetry::CorrectArguments))?;
        let cwd = directory.as_deref()
            .or(self.shell_cwd.as_deref())
            .unwrap_or(&self.workspace);
        let script = args["command"].as_str().filter(|script| !script.trim().is_empty())
            .ok_or_else(|| Error::new("invalid_arguments")
                .explain("Provide a non-empty command.", json!({"field":"command"}))
                .before_execution(ToolRetry::CorrectArguments))?;
        if args["background"] == true {
            if args.get("timeout_seconds").is_some() || args.get("max_output_bytes").is_some() {
                return Err(Error::new("invalid_arguments").explain(
                    "Omit timeout_seconds and max_output_bytes when starting a background command.",
                    Value::Null,
                ).before_execution(ToolRetry::CorrectArguments));
            }
            return self.sessions.start(&self.workspace, cwd.to_owned(), script, cancel, progress).await;
        }
        let limit = match args.get("max_output_bytes") {
            None => 16 * 1024,
            Some(value) => value
                .as_u64()
                .and_then(|n| usize::try_from(n).ok())
                .filter(|n| (1024..=OUTPUT_LIMIT).contains(n))
                .ok_or_else(|| {
                    Error::new("invalid_arguments")
                        .before_execution(ToolRetry::CorrectArguments)
                        .explain(
                            "max_output_bytes must be in the tool's supported range.",
                            json!({"field":"max_output_bytes"}),
                        )
                })?,
        };
        let budget = CommandBudget::from_args(&args)?;
        let mut command = crate::process::shell(script);
        let io = |_| Error::new("local_tool_io_failed");
        std::fs::create_dir_all(&self.workspace).map_err(io)?;
        let changes = if cwd == self.workspace.as_path() {
            self.host
                .track_command(&context.event_id, &self.workspace, cancel.clone())
                .await?
        } else {
            None
        };
        if let Some(change) = &changes {
            change.set_temp(&mut command);
        }
        let process = crate::process::spawn(
            command
                .current_dir(cwd)
                .env("ANT3_WORKSPACE", &self.workspace)
                .env("PATH", execution_path())
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped()),
        )
        .map_err(|error| io(error).before_execution(ToolRetry::DoNotRetry))?;
        progress.command_spawned();
        let result = budget.collect(process, progress, cancel, limit).await;
        if let Some(change) = changes
            && change.finish().await
        {
            progress.effect_committed();
        }
        let mut content = result?;
        content["workdir"] = json!(cwd);
        Ok(ToolOutput {
            changed: content["success"] == true,
            content,
        })
    }
}
