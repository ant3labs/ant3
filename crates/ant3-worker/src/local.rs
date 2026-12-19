//! Local tools for trusted single-user workers. Commands inherit the daemon account.
use super::*;
use std::{
    ffi::{OsStr, OsString},
    path::PathBuf,
    process::Stdio,
};
use tokio::io::AsyncReadExt;
use tokio::time::{Duration, Instant};

use crate::limits::{COMMAND_IDLE_SECONDS, COMMAND_MAX_SECONDS, COMMAND_OUTPUT_BYTES as OUTPUT_LIMIT, COMMAND_TIMEOUT_SECONDS};

pub(super) struct LocalTool {
    pub name: &'static str,
    pub store: Store,
    pub workspace: PathBuf,
    pub shell_cwd: Option<PathBuf>,
}

fn tool_directories(path: Option<&OsStr>, home: Option<PathBuf>) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    let inherited = path.into_iter().flat_map(std::env::split_paths);
    let user_dirs = home
        .into_iter()
        .flat_map(|home| [home.join(".local/bin"), home.join(".bun/bin")]);
    #[cfg(target_os = "macos")]
    let platform_dirs = ["/opt/homebrew/bin", "/opt/homebrew/sbin"];
    #[cfg(not(target_os = "macos"))]
    let platform_dirs: [&str; 0] = [];
    let defaults = platform_dirs.into_iter().chain([
        "/usr/local/bin",
        "/usr/local/sbin",
        "/usr/bin",
        "/bin",
        "/usr/sbin",
        "/sbin",
    ]);
    for directory in inherited
        .chain(user_dirs)
        .chain(defaults.map(PathBuf::from))
    {
        if directory.is_absolute() && !paths.contains(&directory) {
            paths.push(directory);
        }
    }
    paths
}

pub(super) fn executable_directories() -> Vec<PathBuf> {
    tool_directories(std::env::var_os("PATH").as_deref(), std::env::home_dir())
}

fn execution_path() -> OsString {
    std::env::join_paths(executable_directories())
        .unwrap_or_else(|_| std::env::var_os("PATH").unwrap_or_else(|| "/usr/bin:/bin".into()))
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
        self.tail.drain(..self.tail.len().saturating_sub(limit - head_limit));
    }

    fn finish(self) -> Value {
        let Self { mut head, mut tail, total, .. } = self;
        let (text, omitted) = if total == head.len() + tail.len() {
            head.extend(tail);
            (String::from_utf8_lossy(&head).into_owned(), 0)
        } else {
            let head = &head[..super::actions::complete_utf8_len(&head)];
            let tail = tail.make_contiguous();
            let start = tail.iter().take(3).take_while(|b| **b & 0xc0 == 0x80).count();
            let tail = &tail[start..];
            let omitted = total - head.len() - tail.len();
            let text = format!("{}\n... [{omitted} bytes omitted] ...\n{}",
                String::from_utf8_lossy(head), String::from_utf8_lossy(tail));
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
            let seconds = value.as_u64().filter(|n| (1..=COMMAND_MAX_SECONDS).contains(n))
                .ok_or_else(|| Error::new("invalid_arguments"))?;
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
            if let Some(exit) = status && out.eof && err.eof {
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
        Ok(json!({"error":"command_timeout","success":false,"exit_code":null,
            "reason":if quiet < deadline { "idle" } else { "deadline" },
            "elapsed_ms":started.elapsed().as_millis() as u64,
            "outcome_unknown":true,"stdout":out.finish(),"stderr":err.finish(),
            "message":"Command timed out. Check partial effects before retrying. Fix stalled commands or use exec_command for long jobs."}))
    }
}

#[async_trait::async_trait]
impl Tool for LocalTool {
    fn spec(&self) -> ToolSpec {
        if self.name != "bash" {
            return super::workspaces::text::spec(self.name);
        }
        let description = match (self.name, &self.shell_cwd) {
            ("bash", Some(cwd)) => format!(
                "Run a noninteractive Bash command starting in {}. Use \"$ANT3_WORKSPACE\" for instance files, including task attachments. Inspect exit_code, stdout and stderr.",
                cwd.display()
            ),
            _ => "Run a Bash command in the workspace. Inspect exit_code, stdout and stderr.".into(),
        };
        #[cfg(windows)]
        let description = description.replace("Bash", "Windows PowerShell").replace("$ANT3_WORKSPACE", "$env:ANT3_WORKSPACE");
        ToolSpec {
            name: self.name.into(),
            description,
            mutates: true,
            parameters: json!({"type":"object","properties":{"command":{"type":"string"},
                "timeout_seconds":{"type":"integer","minimum":1,"maximum":COMMAND_MAX_SECONDS,
                    "description":format!("Override both limits with a fixed deadline in seconds. Default: stop after {COMMAND_IDLE_SECONDS}s without output or {COMMAND_TIMEOUT_SECONDS}s total. Use exec_command for longer jobs.")},
                "track_paths":crate::workspaces::changes::tracking_schema(),
                "max_output_bytes":{"type":"integer","minimum":1024,"maximum":OUTPUT_LIMIT,
                    "description":"Per stream, default 16384. Longer output retains the start and final diagnostics. Narrow commands when truncated."}
            },"required":["command"],"additionalProperties":false}),
        }
    }
    fn parallel_safe(&self) -> bool {
        self.name == "read"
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
        let directory = crate::colony_memory::workdir(&self.store, &args)?;
        if self.name != "bash" {
            let root = directory.unwrap_or_else(|| self.workspace.clone());
            let mut args = args;
            if let Some(fields) = args.as_object_mut() { fields.remove("workdir"); }
            let name = self.name;
            let store=self.store.clone();
            let run=context.event_id.split(":resume:").next().unwrap().to_string();
            return tokio::task::spawn_blocking(move || {
                let change=if name!="read" {
                    crate::workspaces::changes::FileChange::start(&store,&run,&root,args["path"].as_str().unwrap_or_default(),args["expected_digest"].as_str()).map_err(|e|Error::new(e.1))?
                }else{None};
                if change.is_some() && name=="write" && args.get("expected_digest").is_none(){args["create_only"]=json!(true);}
                let result=super::workspaces::text::run(&root,name,args,cancel)?;
                if let Some(change)=change {change.finish(result.content["digest"].as_str().unwrap()).map_err(|e|Error::new(e.1))?;}
                Ok(result)
            })
                .await.map_err(|_| Error::new("workspace_operation_failed"))?;
        }
        let limit = match args.get("max_output_bytes") {
            None => 16 * 1024,
            Some(value) => value.as_u64().and_then(|n| usize::try_from(n).ok())
                .filter(|n| (1024..=OUTPUT_LIMIT).contains(n))
                .ok_or_else(|| Error::new("invalid_arguments"))?,
        };
        let budget = CommandBudget::from_args(&args)?;
        let mut command = crate::process::shell(args["command"].as_str().ok_or_else(|| Error::new("invalid_local_tool_input"))?);
        let io = |_| Error::new("local_tool_io_failed");
        std::fs::create_dir_all(&self.workspace).map_err(io)?;
        let cwd = directory.as_ref().or(self.shell_cwd.as_ref()).unwrap_or(&self.workspace);
        let changes=crate::workspaces::changes::CommandChange::start(
            &self.store,&context.event_id,&self.workspace,&args["track_paths"]).await?;
        if let Some(change)=&changes { change.set_temp(&mut command); }
        let process = crate::process::spawn(command
            .current_dir(cwd)
            .env("ANT3_WORKSPACE", &self.workspace)
            .env("PATH", execution_path())
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
        ).map_err(io)?;
        let mut content = budget.collect(process, progress, cancel, limit).await?;
        content["workdir"] = json!(cwd);
        if let Some(change)=changes {change.finish().await;}
        Ok(ToolOutput {
            changed: content["success"] == true,
            content,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bash_validates_deadlines_before_spawning() {
        let default = CommandBudget::from_args(&json!({})).unwrap();
        assert_eq!(default.idle, Duration::from_secs(300));
        assert_eq!(default.total, Duration::from_secs(1800));
        let long = CommandBudget::from_args(&json!({"timeout_seconds":3600})).unwrap();
        assert_eq!(long.idle, long.total);
        for invalid in [json!(0), json!(-1), json!(3601), json!(1.5), json!("1")] {
            assert!(CommandBudget::from_args(&json!({"timeout_seconds":invalid})).is_err());
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn bash_bounds_inherited_pipes_and_continuous_output() {
        for (script, reason) in [
            ("printf started; sleep 30 & exit 0", "idle"),
            ("while :; do printf running >&2; sleep 0.03; done", "deadline"),
        ] {
            let process = crate::process::spawn(crate::process::shell(script)
                .stdout(Stdio::piped()).stderr(Stdio::piped())).unwrap();
            let budget = CommandBudget {
                idle: Duration::from_millis(500),
                total: Duration::from_millis(1200),
            };
            let progress = ToolProgress::default();
            let run = budget.collect(process, &progress, CancellationToken::new(), 1024);
            let output = tokio::time::timeout(Duration::from_secs(5), run).await.unwrap().unwrap();
            assert_eq!(output["error"], "command_timeout");
            assert_eq!(output["reason"], reason);
            if reason == "idle" {
                assert_eq!(output["stdout"]["text"], "started");
            } else {
                assert!(output["stderr"]["bytes"].as_u64().unwrap() > 7);
            }
        }
    }

    #[test]
    fn noisy_build_retains_both_ends_and_omitted_byte_count() {
        let log = format!("building...\n{}\nerror: 编译失败\n", "进度".repeat(100_000));
        let mut capture = Capture::default();
        for chunk in log.as_bytes().chunks(4096) {
            capture.push(chunk, OUTPUT_LIMIT);
        }
        let output = capture.finish();
        let text = output["text"].as_str().unwrap();
        assert!(text.starts_with("building..."));
        assert!(text.ends_with("error: 编译失败\n"));
        assert!(!text.contains('\u{fffd}'));
        assert_eq!(output["truncated"], true);
        assert!(output["omitted_bytes"].as_u64().unwrap() > 0);
    }

    #[tokio::test]
    async fn read_reports_skipped_entries_and_bash_can_extract_one() {
        use std::io::{Cursor, Write};
        let workspace = std::env::temp_dir().join(format!("ant3-zip-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&workspace).unwrap();
        let mut archive = zip::ZipWriter::new(Cursor::new(Vec::new()));
        archive.start_file("image.png", zip::write::SimpleFileOptions::default()).unwrap();
        archive.write_all(b"\x89PNG\r\n\x1a\n\0").unwrap();
        let original = archive.finish().unwrap().into_inner();
        let path = workspace.join("chat.zip");
        std::fs::write(&path, &original).unwrap();
        let store = Store::memory().unwrap();
        let tool = |name| LocalTool { name, store:store.clone(), workspace:workspace.clone(), shell_cwd:None };
        let ctx = Context {
            run_id:"zip".into(), source:"test".into(), event_id:"test".into(),
            task:"test".into(), original_text:String::new(), metadata:Value::Null,
        };
        let cancel = CancellationToken::new();
        let first = tool("read").execute(&ctx, json!({"path":"chat.zip"}),cancel.clone()).await.unwrap();
        assert_eq!(first.content["incomplete"],true);
        assert_eq!(first.content["skipped_binary_entries"],1);
        let command = tool("bash").execute(&ctx,
            json!({"command":"unzip -p chat.zip image.png > preview.png"}),cancel.clone()).await.unwrap();
        assert_eq!(command.content["exit_code"],0);
        let image = tool("read").execute(&ctx,json!({"path":"preview.png"}),cancel).await.unwrap();
        assert_eq!(image.content["image_type"],"image/png");
        assert_eq!(std::fs::read(path).unwrap(),original);
        std::fs::remove_dir_all(workspace).unwrap();
    }

    #[test]
    fn supplements_daemon_path_without_changing_absolute_path_priority() {
        let directories = tool_directories(
            Some(OsStr::new("/custom/bin:.:/usr/bin::/custom/bin")),
            Some(PathBuf::from("/example/home")),
        );
        assert_eq!(
            directories[..2],
            [PathBuf::from("/custom/bin"), PathBuf::from("/usr/bin")]
        );
        assert_eq!(
            directories
                .iter()
                .filter(|dir| dir.as_path() == std::path::Path::new("/custom/bin"))
                .count(),
            1
        );
        assert!(directories.contains(&PathBuf::from("/example/home/.local/bin")));
        assert!(directories.iter().all(|dir| dir.is_absolute()));
        #[cfg(target_os = "macos")]
        assert!(directories.contains(&PathBuf::from("/opt/homebrew/bin")));
    }
}

/// A fresh working directory, not an OS sandbox. Only trusted, full-access
/// workshop members may run these tools. Never inherit the daemon project cwd.
pub struct Scratch {
    dir: tempfile::TempDir,
    tools: Vec<LocalTool>,
    store: Store,
}

impl Scratch {
    pub const FILE_LIMIT: usize = 1024 * 1024;
    pub fn enabled(store: &Store) -> bool {
        store.workshop_permissions(AntKind::Worker).is_ok_and(|p|
            p.mode==Some(permissions::ApprovalMode::FullAccess)
                && p.allows("bash") && p.allows("write"))
    }
    pub fn new(store:&Store, required:&[String]) -> Result<Self> {
        if !Self::enabled(store) || !ant3_platform::board::portable_tools(required) || required.is_empty() {
            return Err(Error::new("workspace_denied"));
        }
        let dir=tempfile::Builder::new().prefix("ant3-run-").tempdir().map_err(|_|Error::new("workspace_unavailable"))?;
        let tools=["read","write","edit","bash"].into_iter()
            .filter(|name|required.iter().any(|n| n==name))
            .map(|name|LocalTool{name,store:store.clone(),workspace:dir.path().to_owned(),shell_cwd:None}).collect();
        Ok(Self{dir,tools,store:store.clone()})
    }
    pub fn specs(&self) -> Vec<ToolSpec> {
        let mut specs=self.tools.iter().map(Tool::spec).collect::<Vec<_>>();
        specs.push(ToolSpec{name:"publish_file".into(),description:"Publish a finished file from this temporary workspace to the shared task. Maximum 1 MiB per file. Return its artifact ID to the parent.".into(),mutates:true,parameters:json!({"type":"object","properties":{"path":{"type":"string"}},"required":["path"],"additionalProperties":false})});
        specs
    }
    pub fn artifact(&self,path:&str) -> Result<Vec<u8>> {
        use std::io::Read;
        let invalid=||Error::new("invalid_workspace_publication");
        if !Self::enabled(&self.store) {return Err(invalid());}
        let file=crate::workspaces::resolved(self.dir.path(),path).map_err(|_|invalid())?;
        if !file.is_file() {return Err(invalid());}
        let mut bytes=Vec::new();
        std::fs::File::open(file).and_then(|f|f.take(Self::FILE_LIMIT as u64+1).read_to_end(&mut bytes)).map_err(|_|invalid())?;
        if bytes.len()>Self::FILE_LIMIT {return Err(Error::new("workspace_artifact_too_large"));}
        Ok(bytes)
    }
    pub async fn run(&self, run:&str, call:&Call, cancel:CancellationToken) -> Result<ToolOutput> {
        let tool=self.tools.iter().find(|t|t.name==call.name).ok_or_else(||Error::new("tool_denied"))?;
        if !Self::enabled(&self.store) || call.arguments.get("workdir").is_some() || cancel.is_cancelled() {
            return Err(Error::new("workspace_denied"));
        }
        let ctx=Context{run_id:run.into(),source:"workshop".into(),event_id:call.id.clone(),task:String::new(),original_text:String::new(),metadata:Value::Null};
        tool.execute(&ctx,call.arguments.clone(),cancel).await
    }
}

#[cfg(unix)]
#[tokio::test]
async fn scratch_requires_live_rights_and_returns_actual_file_bytes() {
    let store=Store::memory().unwrap();
    let tools=vec!["bash".into(),"read".into()];
    assert!(Scratch::new(&store,&tools).is_err());
    store.update_settings(json!({"ant_permissions":{"worker":{"mode":"full_access"}}})).unwrap();
    let work=Scratch::new(&store,&tools).unwrap();
    let run=|name:&str,arguments|Call{id:"a".into(),name:name.into(),arguments};
    let call=run("bash",json!({"command":"printf 'a,b\n1,2\n' > result.csv"}));
    let cancel=CancellationToken::new();
    assert_eq!(work.run("id",&call,cancel.clone()).await.unwrap().content["exit_code"],0);
    assert_eq!(work.artifact("result.csv").unwrap(),b"a,b\n1,2\n");
    assert!(work.artifact("../result.csv").is_err());
    assert!(work.run("id",&run("read",json!({"path":"result.csv","workdir":"/"})),cancel.clone()).await.is_err());
    assert!(work.run("id",&run("write",json!({})),cancel.clone()).await.is_err());
    store.update_settings(json!({"ant_permissions":{"worker":{"mode":"ask"}}})).unwrap();
    assert!(work.run("id",&call,cancel).await.is_err());
    assert!(work.artifact("result.csv").is_err());
}
