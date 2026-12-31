use super::*;
// Drain both pipes independently, including while the model is doing other work.
// Retain a bounded tail for non-consuming log inspection.
#[derive(Default)]
struct Transcript {
    chunks: std::collections::VecDeque<(&'static str, String)>,
    bytes: usize,
    dropped: usize,
}

impl Transcript {
    fn append(&mut self, channel: &'static str, text: String) {
        self.bytes += text.len();
        self.chunks.push_back((channel, text));
        while self.bytes > 65536 {
            let (_, old) = self.chunks.pop_front().unwrap();
            self.bytes -= old.len();
            self.dropped += old.len();
        }
    }
}

pub(super) struct Process {
    log: Arc<std::sync::Mutex<Transcript>>,
    overflow: Arc<std::sync::atomic::AtomicUsize>,
    started: tokio::time::Instant,
    directory: PathBuf,
    _group: crate::process::Group,
    child: Child,
    input: Option<ChildStdin>,
    messages: mpsc::Receiver<(&'static str, String)>,
    last_activity: tokio::time::Instant,
    empty_polls: u32,
}

impl Process {
    fn launch(
        root: &Path,
        directory: PathBuf,
        command: &str,
    ) -> Result<Self> {
        std::fs::create_dir_all(root).map_err(|_| Error::new("workspace_io_error"))?;
        let mut command = crate::process::shell(command);
        let (mut child, group) = crate::process::spawn(
            command
                .current_dir(&directory)
                .env("ANT3_WORKSPACE", root)
                .env(
                    "PATH",
                    std::env::join_paths(crate::executable_directories())
                        .map_err(|_| Error::new("invalid_path"))?,
                )
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped()),
        )
        .map_err(|_| Error::new("command_spawn_failed"))?;
        let (sender, messages) = mpsc::channel(128);
        let log = Arc::new(std::sync::Mutex::new(Transcript::default()));
        let overflow = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let output: Box<dyn tokio::io::AsyncRead + Unpin + Send> =
            Box::new(child.stdout.take().unwrap());
        for (channel, mut pipe) in [
            ("stdout", output),
            ("stderr", Box::new(child.stderr.take().unwrap())),
        ] {
            let sender = sender.clone();
            let log = log.clone();
            let overflow = overflow.clone();
            tokio::spawn(async move {
                let mut bytes = [0; 4096 + 3];
                let mut pending = 0;
                while let Ok(count) = pipe.read(&mut bytes[pending..]).await {
                    let length = pending + count;
                    let end = if count == 0 {
                        length
                    } else {
                        complete_utf8_len(&bytes[..length])
                    };
                    if end > 0 {
                        let text = String::from_utf8_lossy(&bytes[..end]).into_owned();
                        log.lock().unwrap().append(channel, text.clone());
                        match sender.try_send((channel, text)) {
                            Ok(()) => {}
                            Err(mpsc::error::TrySendError::Closed(_)) => break,
                            Err(mpsc::error::TrySendError::Full((_, discarded))) => {
                                overflow.fetch_add(
                                    discarded.len(),
                                    std::sync::atomic::Ordering::Relaxed,
                                );
                            }
                        }
                    }
                    if count == 0 {
                        break;
                    }
                    bytes.copy_within(end..length, 0);
                    pending = length - end;
                }
            });
        }
        Ok(Self {
            directory,
            log,
            overflow,
            started: tokio::time::Instant::now(),
            _group: group,
            input: child.stdin.take(),
            child,
            messages,
            last_activity: tokio::time::Instant::now(),
            empty_polls: 0,
        })
    }

    async fn stop(mut self) {
        drop(self._group);
        let _ = tokio::time::timeout(Duration::from_secs(2), self.child.wait()).await;
    }

    fn status(&mut self, id: &str, logs: bool) -> Result<Value> {
        let exit = self.child.try_wait().map_err(|_| Error::new("command_wait_failed"))?;
        let mut value = json!({"command_id":id,"workdir":self.directory,"running":exit.is_none(),
            "elapsed_ms":self.started.elapsed().as_millis(),"exit_code":exit.and_then(|s|s.code()),
            "success":exit.map(|s|s.success()),"pending_output":!self.messages.is_empty()});
        if logs {
            let log = self.log.lock().unwrap();
            value["truncated_bytes"] = json!(log.dropped);
            for channel in ["stdout", "stderr"] {
                value[channel] = json!(
                    log.chunks
                        .iter()
                        .filter(|(c, _)| *c == channel)
                        .map(|(_, s)| s.as_str())
                        .collect::<String>()
                );
            }
        }
        Ok(value)
    }

    async fn poll(&mut self, args: &Value, cancel: CancellationToken) -> Result<Value> {
        let mut response = json!({"workdir":self.directory,"running":true});
        let mut stdout = String::new();
        let mut stderr = String::new();
        let mut wait =
            Duration::from_millis(args["yield_ms"].as_u64().unwrap_or(1000).clamp(25, 30000));
        let floor = [2, 15, 30][self.empty_polls.min(2) as usize];
        wait = wait.max(Duration::from_secs(floor));
        let read = async {
            let mut total = 0;
            loop {
                // Coalesce a burst without holding fresh output until the backoff expires.
                let message = if total > 0 {
                    match tokio::time::timeout(Duration::from_millis(40), self.messages.recv())
                        .await
                    {
                        Ok(message) => message,
                        Err(_) => return Ok(()),
                    }
                } else {
                    self.messages.recv().await
                };
                let Some((channel, text)) = message else {
                    break;
                };
                total += text.len();
                if channel == "stdout" {
                    stdout.push_str(&text);
                } else {
                    stderr.push_str(&text);
                }
                if total >= 65536 {
                    return Ok(());
                }
            }
            let status = if total > 0 {
                // Pipes can close just before exit, or long before a quiet process ends.
                match tokio::time::timeout(Duration::from_millis(40), self.child.wait()).await {
                    Ok(status) => status,
                    Err(_) => return Ok(()),
                }
            } else {
                self.child.wait().await
            }
            .map_err(|_| Error::new("command_wait_failed"))?;
            response["running"] = false.into();
            response["success"] = status.success().into();
            response["exit_code"] = json!(status.code());
            Ok(())
        };
        tokio::select! {
            _ = cancel.cancelled() => return Err(Error::new("cancelled")),
            result = tokio::time::timeout(wait,read) => if let Ok(result) = result { result?; },
        }
        if response["running"] == true && stdout.is_empty() && stderr.is_empty() {
            self.empty_polls = self.empty_polls.saturating_add(1);
            let idle = self.last_activity.elapsed();
            response["empty_polls"] = self.empty_polls.into();
            response["idle_ms"] = json!(idle.as_millis());
            if self.empty_polls >= 2 && idle >= Duration::from_secs(15) {
                response["stalled"] = true.into();
                response["guidance"] = "No new output. Share verified partial results and outstanding scope now. Check for required input or do independent work. Cancel only a dispensable probe you started; keep waiting for essential work.".into();
            }
        } else {
            self.empty_polls = 0;
            self.last_activity = tokio::time::Instant::now();
        }
        let dropped = self.overflow.swap(0, std::sync::atomic::Ordering::Relaxed);
        if dropped > 0 {
            response["skipped_output_bytes"] = json!(dropped);
        }
        response["stdout"] = stdout.into();
        response["stderr"] = stderr.into();
        Ok(response)
    }
}

#[derive(Default)]
pub(super) struct Sessions(Mutex<HashMap<String, Process>>);

impl Sessions {
    pub async fn start(
        &self,
        root: &Path,
        directory: PathBuf,
        command: &str,
        cancel: CancellationToken,
        progress: &ToolProgress,
    ) -> Result<ToolOutput> {
        let mut sessions = self.0.lock().await;
        if cancel.is_cancelled() {
            return Err(Error::new("cancelled").before_execution(ToolRetry::DoNotRetry));
        }
        if sessions.len() >= 4 {
            return Err(Error::new("command_session_limit")
                .before_execution(ToolRetry::SafeAfterRefresh));
        }
        // Background commands outlive the call and cannot hold the workspace write lock.
        let process = Process::launch(root, directory, command)
            .map_err(|error| error.before_execution(ToolRetry::DoNotRetry))?;
        progress.command_spawned();
        let id = uuid::Uuid::new_v4().to_string();
        sessions.insert(id.clone(), process);
        Ok(ToolOutput {
            content: json!({"running":true,"command_id":id}),
            changed: true,
        })
    }
}

#[derive(Clone, Copy)]
pub(super) enum CommandTool {
    Output,
    Input,
    Stop,
}

pub(super) struct SessionTool {
    pub kind: CommandTool,
    pub sessions: Arc<Sessions>,
}

#[async_trait::async_trait]
impl Tool for SessionTool {
    fn spec(&self) -> ToolSpec {
        let id = json!({"type":"string","minLength":1,"description":"ID returned when starting the background command."});
        let (name, description, properties) = match self.kind {
            CommandTool::Output => (
                "shell.output",
                "Read output and exit status for an existing background command. Default waits briefly for new output. Use view=status for status only or view=tail for recent logs without consuming new output.",
                json!({"command_id":id,"view":{"type":"string","enum":["new","status","tail"]},"yield_ms":{"type":"integer","minimum":25,"maximum":30000}}),
            ),
            CommandTool::Input => (
                "shell.input",
                "Send input to an existing background command, or close its stdin with eof=true. Never send secrets.",
                json!({"command_id":id,"chars":{"type":"string","minLength":1},"eof":{"type":"boolean"}}),
            ),
            CommandTool::Stop => (
                "shell.stop",
                "Stop an existing background command and its processes.",
                json!({"command_id":id}),
            ),
        };
        ToolSpec {
            name: name.into(),
            description: description.into(),
            parameters: json!({"type":"object","properties":properties,"required":["command_id"],"additionalProperties":false}),
            mutates: !matches!(self.kind, CommandTool::Output),
        }
    }

    fn parallel_safe(&self) -> bool {
        false
    }

    async fn execute(
        &self,
        _: &Context,
        args: Value,
        cancel: CancellationToken,
    ) -> Result<ToolOutput> {
        let invalid = || Error::new("invalid_arguments").before_execution(ToolRetry::CorrectArguments);
        let id = args["command_id"].as_str().filter(|id| !id.is_empty()).ok_or_else(invalid)?;
        let mut sessions = self.sessions.0.lock().await;
        if cancel.is_cancelled() {
            return Err(Error::new("cancelled").before_execution(ToolRetry::DoNotRetry));
        }
        let missing = || Error::new("command_session_closed").before_execution(ToolRetry::CorrectArguments);
        let (content, changed) = match self.kind {
            CommandTool::Output => {
                let process = sessions.get_mut(id).ok_or_else(missing)?;
                let mut content = match args["view"].as_str() {
                    Some("status") => process.status(id, false)?,
                    Some("tail") => process.status(id, true)?,
                    Some("new") | None => {
                        let content = process.poll(&args, cancel).await?;
                        if content["running"] == false {
                            sessions.remove(id);
                        }
                        content
                    }
                    _ => return Err(invalid()),
                };
                content["command_id"] = json!(id);
                (content, false)
            }
            CommandTool::Input => {
                let process = sessions.get_mut(id).ok_or_else(missing)?;
                let chars = args["chars"].as_str().filter(|value| !value.is_empty());
                if chars.is_none() && args["eof"] != true {
                    return Err(invalid());
                }
                let input = process.input.as_mut().ok_or_else(|| {
                    Error::new("stdin_closed").before_execution(ToolRetry::DoNotRetry)
                })?;
                if let Some(chars) = chars {
                    tokio::time::timeout(Duration::from_secs(5), input.write_all(chars.as_bytes()))
                        .await
                        .map_err(|_| Error::new("stdin_timeout"))?
                        .map_err(|_| Error::new("stdin_closed"))?;
                }
                if args["eof"] == true {
                    process.input.take();
                }
                (json!({"command_id":id,"success":true}), true)
            }
            CommandTool::Stop => {
                sessions.remove(id).ok_or_else(missing)?.stop().await;
                (json!({"command_id":id,"success":true,"cancelled":true,"running":false}), true)
            }
        };
        Ok(ToolOutput { content, changed })
    }
}
