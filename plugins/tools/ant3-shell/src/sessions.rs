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
    changes: Option<Box<dyn CommandChange>>,
}

impl Process {
    fn launch(
        root: &PathBuf,
        directory: Option<PathBuf>,
        command: &str,
        background: bool,
        changes: Option<Box<dyn CommandChange>>,
    ) -> Result<Self> {
        std::fs::create_dir_all(root).map_err(|_| Error::new("workspace_io_error"))?;
        let directory = directory.unwrap_or_else(|| root.clone());
        let mut command = crate::process::shell(command);
        if let Some(change) = &changes {
            change.set_temp(&mut command);
        }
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
                            Err(mpsc::error::TrySendError::Full(item)) if !background => {
                                if sender.send(item).await.is_err() {
                                    break;
                                }
                            }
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
            changes,
        })
    }

    async fn stop(mut self, progress: &ToolProgress) {
        drop(self._group);
        let _ = tokio::time::timeout(Duration::from_secs(2), self.child.wait()).await;
        if let Some(change) = self.changes.take()
            && change.finish().await
        {
            progress.effect_committed();
        }
    }

    async fn status(&mut self, id: &str, logs: bool, progress: &ToolProgress) -> Result<Value> {
        let exit = self
            .child
            .try_wait()
            .map_err(|_| Error::new("command_wait_failed"))?;
        if exit.is_some()
            && let Some(change) = self.changes.take()
            && change.finish().await
        {
            progress.effect_committed();
        }
        let mut value = json!({"session_id":id,"workdir":self.directory,"running":exit.is_none(),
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
        let passive = args["session_id"].is_string()
            && args["chars"].as_str().is_none_or(str::is_empty)
            && args["eof"] != true;
        let mut wait =
            Duration::from_millis(args["yield_ms"].as_u64().unwrap_or(1000).clamp(25, 30000));
        if passive {
            let floor = [2, 15, 30][self.empty_polls.min(2) as usize];
            wait = wait.max(Duration::from_secs(floor));
        }
        let read = async {
            let mut total = 0;
            loop {
                // Coalesce a burst without holding fresh output until the backoff expires.
                let message = if passive && total > 0 {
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
            let status = if passive && total > 0 {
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
        if passive && response["running"] == true && stdout.is_empty() && stderr.is_empty() {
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

pub(super) struct SessionTool {
    pub host: Arc<dyn ShellHost>,
    pub run: String,
    pub root: PathBuf,
    pub name: &'static str,
    pub sessions: Arc<Mutex<HashMap<String, Process>>>,
}

#[async_trait::async_trait]
impl Tool for SessionTool {
    fn spec(&self) -> ToolSpec {
        let string = json!({"type":"string","minLength":1});
        let delay = json!({"type":"integer","minimum":25,"maximum":30000});
        let (description, properties, required) = match self.name {
            "shell.start" => (
                if cfg!(windows) {
                    "Start Windows PowerShell in the workspace. Use $env:ANT3_WORKSPACE and shell.session for background sessions."
                } else {
                    "Start Bash in the workspace. background=true returns a session_id immediately; use shell.session for status, logs or input. Sessions last only for this active Run; finish before waiting or answering."
                },
                json!({"command":string,"yield_ms":delay,"background":{"type":"boolean"}}),
                "command",
            ),
            "shell.session" => (
                "Default poll needs session_id. List sessions with action=list. status or logs inspect one session without consuming output. Send input, close stdin with eof, or cancel one session with cancel=true. Empty reads wait adaptively up to 30s and wake on output. Do independent work before waiting. Do not send secrets.",
                json!({"action":{"enum":["list","logs","status","poll"]},"session_id":string,"chars":{"type":"string"},"eof":{"type":"boolean"},"cancel":{"type":"boolean"},"yield_ms":delay}),
                "",
            ),
            _ => unreachable!(),
        };
        ToolSpec {
            name: self.name.into(),
            description: description.into(),
            mutates: true,
            parameters: json!({"type":"object","properties":properties,"required":if required.is_empty(){vec![]}else{vec![required]},"additionalProperties":false}),
        }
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
        _: &Context,
        args: Value,
        cancel: CancellationToken,
        progress: &ToolProgress,
    ) -> Result<ToolOutput> {
        progress.observe_effects();
        if self.name == "shell.start" {
            progress.preparing_command();
        }
        let invalid = || Error::new("invalid_arguments");
        let string = |key: &str| {
            args[key]
                .as_str()
                .filter(|v| !v.is_empty())
                .ok_or_else(invalid)
        };
        if cancel.is_cancelled() {
            return Err(Error::new("cancelled"));
        }
        let content = {
            let mut sessions = self.sessions.lock().await;
            if self.name == "shell.session"
                && matches!(args["action"].as_str(), Some("list" | "status" | "logs"))
            {
                if args.get("chars").is_some() || args["cancel"] == true || args["eof"] == true {
                    return Err(invalid());
                }
                let content = if args["action"] == "list" {
                    let mut entries = Vec::new();
                    for (id, p) in sessions.iter_mut() {
                        entries.push(p.status(id, false, progress).await?);
                    }
                    json!({"sessions":entries})
                } else {
                    let id = string("session_id")?;
                    sessions
                        .get_mut(id)
                        .ok_or_else(|| Error::new("command_session_closed"))?
                        .status(id, args["action"] == "logs", progress)
                        .await?
                };
                return Ok(ToolOutput {
                    content,
                    changed: false,
                });
            }
            let (id, mut process) = if self.name == "shell.start" {
                if sessions.len() >= 4 {
                    return Err(Error::new("command_session_limit"));
                }
                let directory = self.host.workdir(&args)?;
                let command = string("command")?;
                let background = args["background"] == true;
                // Background sessions stay alive across subsequent tool calls; holding the exclusive
                // workspace lock inside a parked session deadlocks the same or sibling runs.
                let changes = if !background && directory.is_none() {
                    self.host
                        .track_command(&self.run, &self.root, cancel.clone())
                        .await?
                } else {
                    None
                };
                let process = Process::launch(
                    &self.root,
                    directory,
                    command,
                    background,
                    changes,
                )?;
                progress.command_spawned();
                (uuid::Uuid::new_v4().to_string(), process)
            } else {
                let id = string("session_id")?.to_string();
                let process = sessions
                    .remove(&id)
                    .ok_or_else(|| Error::new("command_session_closed"))?;
                (id, process)
            };
            if self.name == "shell.start" && args["background"] == true {
                sessions.insert(id.clone(), process);
                json!({"running":true,"session_id":id})
            } else if args["cancel"] == true {
                process.stop(progress).await;
                json!({"running":false,"cancelled":true})
            } else {
                if let Some(chars) = args["chars"].as_str().filter(|text| !text.is_empty()) {
                    let input = process
                        .input
                        .as_mut()
                        .ok_or_else(|| Error::new("stdin_closed"))?;
                    tokio::time::timeout(Duration::from_secs(5), input.write_all(chars.as_bytes()))
                        .await
                        .map_err(|_| Error::new("stdin_timeout"))?
                        .map_err(|_| Error::new("stdin_closed"))?;
                }
                if args["eof"] == true {
                    process.input.take();
                }
                let mut receipt = match process.poll(&args, cancel).await {
                    Ok(receipt) => receipt,
                    Err(error) => {
                        process.stop(progress).await;
                        return Err(error);
                    }
                };
                if receipt["running"] == true {
                    receipt["session_id"] = json!(id);
                    sessions.insert(id, process);
                } else if let Some(change) = process.changes.take()
                    && change.finish().await
                {
                    progress.effect_committed();
                }
                receipt
            }
        };
        Ok(ToolOutput {
            content,
            changed: true,
        })
    }
}
