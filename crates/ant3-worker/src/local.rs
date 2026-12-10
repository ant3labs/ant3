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
        let (description, fields): (_, &[&str]) = match self.name {
            "bash" => (
                "Run a noninteractive Bash command in the instance workspace, including installed CLI clients. Use rg or grep, sed and tail to select relevant output. Inspect exit_code, stdout and stderr.",
                &["command"],
            ),
            "read" => ("Read a text file in the instance workspace.", &["path"]),
            "write" => (
                "Create or replace a text file in the instance workspace.",
                &["path", "content"],
            ),
            _ => (
                "Replace exactly one occurrence of old_text in a text file. Fails if missing or ambiguous.",
                &["path", "old_text", "new_text"],
            ),
        };
        let properties: serde_json::Map<_, _> = fields
            .iter()
            .map(|k| (k.to_string(), json!({"type":"string"})))
            .collect();
        let description = match (self.name, &self.shell_cwd) {
            ("bash", Some(cwd)) => format!(
                "Run a noninteractive Bash command starting in {}. Use \"$ANT3_WORKSPACE\" for instance files, including task attachments. Inspect exit_code, stdout and stderr.",
                cwd.display()
            ),
            _ => description.into(),
        };
        ToolSpec {
            name: self.name.into(),
            description,
            mutates: self.name != "read",
            parameters: json!({"type":"object","properties":properties,"required":fields,"additionalProperties":false}),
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
        let arg = |key: &str| {
            args[key]
                .as_str()
                .ok_or_else(|| Error::new("invalid_local_tool_input"))
        };
        let mut command = if self.name == "bash" {
            let mut cmd = Command::new("/bin/bash");
            cmd.args(["-c", arg("command")?]);
            cmd
        } else {
            let path = std::path::Path::new(arg("path")?);
            if path.as_os_str().is_empty()
                || path.components().any(|c| {
                    !matches!(
                        c,
                        std::path::Component::Normal(_) | std::path::Component::CurDir
                    )
                })
            {
                return Err(Error::new("invalid_workspace_path"));
            }
            let mut cmd = Command::new("python3");
            cmd.args(["-c", FILE_TOOL, self.name]).arg(path);
            match self.name {
                "write" => {
                    cmd.arg(arg("content")?);
                }
                "edit" => {
                    cmd.args([arg("old_text")?, arg("new_text")?]);
                }
                _ => {}
            }
            cmd
        };
        let io = |_| Error::new("local_tool_io_failed");
        std::fs::create_dir_all(&self.workspace).map_err(io)?;
        let cwd = match self.name {
            "bash" => self.shell_cwd.as_ref().unwrap_or(&self.workspace),
            _ => &self.workspace,
        };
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
            changed: self.name != "read" && status.success(),
        })
    }
}

const FILE_TOOL: &str = r#"
import os, sys, tempfile
from pathlib import Path
mode, filename, *args = sys.argv[1:]
path = Path(filename).resolve()
if not path.is_relative_to(Path.cwd()):
    sys.exit("Path leaves workspace")
if mode == "read":
    with path.open("rb") as source:
        import shutil
        shutil.copyfileobj(source, sys.stdout.buffer)
else:
    if mode == "edit":
        original = path.read_bytes()
        old, new = (s.encode() for s in args)
        if not old or original.count(old) != 1:
            sys.exit("Expected exactly one occurrence")
        data = original.replace(old, new, 1)
    else:
        data = args[0].encode()
    path.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.NamedTemporaryFile(dir=path.parent, delete=False) as f:
        try:
            f.write(data)
            f.flush()
            if path.exists():
                os.fchmod(f.fileno(), path.stat().st_mode)
            os.replace(f.name, path)
        finally:
            Path(f.name).unlink(missing_ok=True)
"#;

#[cfg(test)]
mod tests {
    use super::*;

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
