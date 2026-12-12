//! Local tools for trusted single-user workers. Commands inherit the daemon account.
use super::*;
use std::{
    ffi::{OsStr, OsString},
    path::PathBuf,
    process::Stdio,
};
use tokio::{
    io::{AsyncRead, AsyncReadExt},
    process::Command,
};

use crate::limits::COMMAND_OUTPUT_BYTES as OUTPUT_LIMIT;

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

async fn capture(
    mut stream: impl AsyncRead + Unpin,
    progress: &ToolProgress,
) -> std::io::Result<Value> {
    let mut bytes = Vec::new();
    let mut buffer = [0; 4096];
    let mut total = 0usize;
    loop {
        let n = stream.read(&mut buffer).await?;
        if n == 0 {
            break;
        }
        total += n;
        progress.record_output(n);
        let keep = n.min(OUTPUT_LIMIT - bytes.len());
        bytes.extend_from_slice(&buffer[..keep]);
    }
    Ok(json!({"text":String::from_utf8_lossy(&bytes),"truncated":total > bytes.len()}))
}

// The harness may drop the tool future on timeout, including while its pipes drain.
pub(super) struct ProcessGroup(pub(super) i32);
impl Drop for ProcessGroup {
    fn drop(&mut self) {
        unsafe {
            libc::kill(-self.0, libc::SIGKILL);
        }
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
            _ => "Run a Bash command in the instance workspace. Inspect exit_code, stdout and stderr.".into(),
        };
        ToolSpec {
            name: self.name.into(),
            description,
            mutates: true,
            parameters: json!({"type":"object","properties":{"command":{"type":"string"}},"required":["command"],"additionalProperties":false}),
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
        _: &Context,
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
            return tokio::task::spawn_blocking(move || super::workspaces::text::run(&root, name, args, cancel))
                .await.map_err(|_| Error::new("workspace_operation_failed"))?;
        }
        let mut command = Command::new("/bin/bash");
        command.args(["-c", args["command"].as_str().ok_or_else(|| Error::new("invalid_local_tool_input"))?]);
        let io = |_| Error::new("local_tool_io_failed");
        std::fs::create_dir_all(&self.workspace).map_err(io)?;
        let cwd = directory.as_ref().or(self.shell_cwd.as_ref()).unwrap_or(&self.workspace);
        let mut child = command
            .current_dir(cwd)
            .env("ANT3_WORKSPACE", &self.workspace)
            .env("PATH", execution_path())
            .process_group(0)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .map_err(io)?;
        let _group = ProcessGroup(child.id().unwrap() as i32);
        let stdout = child.stdout.take().unwrap();
        let stderr = child.stderr.take().unwrap();
        let (status, stdout, stderr) = tokio::select! {
            _ = cancel.cancelled() => return Err(Error::new("cancelled")),
            result = async {tokio::try_join!(child.wait(),capture(stdout,progress),capture(stderr,progress))} => result.map_err(io)?,
        };
        Ok(ToolOutput {
            content: json!({"exit_code":status.code(),"stdout":stdout,"stderr":stderr}),
            changed: status.success(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
