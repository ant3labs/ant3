use ant3_plugin_api::tool::*;
use ant3_plugin_api::{CancellationToken, StaticPlugin};
use serde_json::{Value, json};
use std::ffi::{OsStr, OsString};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    process::{Child, ChildStdin},
    sync::{Mutex, mpsc},
};
mod bash;
mod limits;
pub mod process;
mod sessions;

#[async_trait::async_trait]
pub trait CommandChange: Send + Sync {
    fn set_temp(&self, command: &mut tokio::process::Command);
    async fn finish(self: Box<Self>);
}

#[async_trait::async_trait]
pub trait ShellHost: WorkspaceAccess {
    async fn track_command(
        &self,
        delivery: &str,
        root: &Path,
        paths: &Value,
    ) -> Result<Option<Box<dyn CommandChange>>>;
}

fn tracking_schema() -> Value {
    json!({"type":"array","maxItems":32,
        "items":{"type":"string","minLength":1,"maxLength":512},
        "description":"Optional history tracking for regular files under ANT3_WORKSPACE that the command intends to change. Supply workspace-relative paths such as reports/notes.md. Omit this field for commands operating on external directories, read-only commands and scratch files. This field controls history tracking only, not the command's working directory or permission to run."})
}

pub fn plugin(
    host: Arc<dyn ShellHost>,
    run: &str,
    root: PathBuf,
    shell_cwd: Option<PathBuf>,
) -> StaticPlugin {
    let sessions = Arc::new(Mutex::new(HashMap::new()));
    let mut tools: Vec<Arc<dyn Tool>> = vec![Arc::new(bash::Bash {
        host: host.clone(),
        workspace: root.clone(),
        shell_cwd,
    })];
    for name in ["shell.start", "shell.session"] {
        tools.push(Arc::new(sessions::SessionTool {
            host: host.clone(),
            run: run.into(),
            root: root.clone(),
            name,
            sessions: sessions.clone(),
        }));
    }
    StaticPlugin::from_tools("ant3-shell", tools)
}

fn complete_utf8_len(bytes: &[u8]) -> usize {
    let Some(last) = bytes.iter().rposition(|b| b & 0xc0 != 0x80) else {
        return bytes.len();
    };
    match std::str::from_utf8(&bytes[last..]) {
        Err(e) if e.error_len().is_none() => last,
        _ => bytes.len(),
    }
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

fn executable_directories() -> Vec<PathBuf> {
    tool_directories(std::env::var_os("PATH").as_deref(), std::env::home_dir())
}

fn execution_path() -> OsString {
    std::env::join_paths(executable_directories())
        .unwrap_or_else(|_| std::env::var_os("PATH").unwrap_or_else(|| "/usr/bin:/bin".into()))
}
