//! Local tools for trusted single-user workers. Commands inherit the daemon account.
use super::*;
use std::{
    ffi::{OsStr, OsString},
    path::PathBuf,
    process::Stdio,
};
use tokio::io::{AsyncRead, AsyncReadExt};

use crate::limits::COMMAND_OUTPUT_BYTES as OUTPUT_LIMIT;

pub(super) struct LocalTool {
    pub name: &'static str,
    pub store: Store,
    pub workspace: PathBuf,
    pub cache: crate::workspaces::changes::CommandCache,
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

async fn capture(
    mut stream: impl AsyncRead + Unpin,
    progress: &ToolProgress,
    limit: usize,
) -> std::io::Result<Value> {
    let mut head = Vec::new();
    let mut tail = std::collections::VecDeque::<u8>::new();
    let head_limit = limit / 4;
    let tail_limit = limit - head_limit;
    let mut buffer = [0; 4096];
    let mut total = 0usize;
    loop {
        let n = stream.read(&mut buffer).await?;
        if n == 0 {
            break;
        }
        total += n;
        progress.record_output(n);
        let keep = n.min(head_limit - head.len());
        head.extend_from_slice(&buffer[..keep]);
        tail.extend(&buffer[keep..n]);
        tail.drain(..tail.len().saturating_sub(tail_limit));
    }
    let (text, omitted) = if total <= limit {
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
    Ok(json!({"text":text,"truncated":omitted>0,"bytes":total,"omitted_bytes":omitted}))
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
            _ => "Run a Bash command in the instance workspace. Inspect exit_code, stdout and stderr.".into(),
        };
        #[cfg(windows)]
        let description = description.replace("Bash", "Windows PowerShell").replace("$ANT3_WORKSPACE", "$env:ANT3_WORKSPACE");
        ToolSpec {
            name: self.name.into(),
            description,
            mutates: true,
            parameters: json!({"type":"object","properties":{"command":{"type":"string"},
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
        let mut command = crate::process::shell(args["command"].as_str().ok_or_else(|| Error::new("invalid_local_tool_input"))?);
        let io = |_| Error::new("local_tool_io_failed");
        std::fs::create_dir_all(&self.workspace).map_err(io)?;
        let cwd = directory.as_ref().or(self.shell_cwd.as_ref()).unwrap_or(&self.workspace);
        let changes=self.cache.start(&self.store,&context.event_id,&self.workspace).await?;
        let view=changes.as_ref().map_or(self.workspace.as_path(),|change| change.view());
        let execution_cwd=cwd.strip_prefix(&self.workspace).map_or_else(|_|cwd.clone(),|path|view.join(path));
        if let Some(change)=&changes { change.set_temp(&mut command); }
        let (mut child, _group) = crate::process::spawn(command
            .current_dir(execution_cwd)
            .env("ANT3_WORKSPACE", view)
            .env("PATH", execution_path())
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
        ).map_err(io)?;
        let stdout = child.stdout.take().unwrap();
        let stderr = child.stderr.take().unwrap();
        let (status, stdout, stderr) = tokio::select! {
            _ = cancel.cancelled() => return Err(Error::new("cancelled")),
            result = async {tokio::try_join!(child.wait(),capture(stdout,progress,limit),capture(stderr,progress,limit))} => result.map_err(io)?,
        };
        if let Some(change)=changes {change.finish().await?;}
        Ok(ToolOutput {
            content: json!({"workdir":cwd,"exit_code":status.code(),"success":status.success(),"stdout":stdout,"stderr":stderr}),
            changed: status.success(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn noisy_build_retains_both_ends_and_omitted_byte_count() {
        let log = format!("building...\n{}\nerror: 编译失败\n", "进度".repeat(100_000));
        let output = capture(log.as_bytes(), &ToolProgress::default(), OUTPUT_LIMIT).await.unwrap();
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
        let tool = |name| LocalTool { name, store:store.clone(), workspace:workspace.clone(), cache: Default::default(), shell_cwd:None };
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
            .map(|name|LocalTool{name,store:store.clone(),workspace:dir.path().to_owned(),cache: Default::default(), shell_cwd:None}).collect();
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
