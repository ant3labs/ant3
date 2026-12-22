//! Workspace primitives needed by ACP's tracked external sessions.

pub(crate) mod changes;

use ant3_platform::store::Store;
use ant3_plugin_api::{error::{Fault, PResult, fault}, identity::valid_name, workspace::WORKSPACE_ARTIFACT_BYTES as MAX_ARTIFACT_BYTES};
use std::{
    fs,
    io::Read,
    path::{Component, Path, PathBuf},
};
use serde_json::{Value, json};

fn io(_: std::io::Error) -> Fault { fault(500, "workspace_io_error") }
fn relative(path: &str) -> PResult<PathBuf> {
    let p = Path::new(path);
    if p.is_absolute() || path.len() > 512 || (!cfg!(windows) && path.contains('\\')) || (cfg!(windows) && path.contains(':')) || p.components().any(|c| !matches!(c, Component::Normal(_) | Component::CurDir)) {
        return Err(fault(400, "invalid_workspace_path"));
    }
    Ok(p.components().filter(|c| !matches!(c, Component::CurDir)).collect())
}
fn scratch(task: &str) -> PResult<String> {
    if !valid_name(task) { return Err(fault(400, "invalid_task_id")); }
    Ok(format!(".tmp/task-{task}"))
}
fn temporary_path(store: &Store, instance: &str) -> PResult<String> {
    match store.workspace_owner(instance)? {
        Some((task, _)) => scratch(&task),
        None if valid_name(instance) => Ok(format!(".tmp/agent-{instance}")),
        None => Err(fault(400, "invalid_instance_id")),
    }
}
pub(crate) fn resolved(root: &Path, path: &str) -> PResult<PathBuf> {
    if root.is_symlink() { return Err(fault(400, "workspace_symlink_not_supported")); }
    let p = relative(path)?;
    let mut current = root.to_path_buf();
    for c in p.components() {
        current.push(c);
        if let Ok(meta) = fs::symlink_metadata(&current) && meta.file_type().is_symlink() {
            return Err(fault(400, "workspace_symlink_not_supported"));
        }
    }
    Ok(current)
}
pub(crate) fn read_publication(path: &Path) -> PResult<Vec<u8>> {
    let meta = fs::metadata(path).map_err(|error| if error.kind() == std::io::ErrorKind::NotFound { fault(404, "workspace_file_not_found") } else { io(error) })?;
    if !meta.is_file() { return Err(fault(400, "workspace_file_invalid")); }
    if meta.len() > MAX_ARTIFACT_BYTES as u64 { return Err(fault(400, "workspace_artifact_too_large")); }
    let mut content = Vec::new();
    fs::File::open(path).map_err(io)?.take(MAX_ARTIFACT_BYTES as u64 + 1).read_to_end(&mut content).map_err(io)?;
    if content.len() > MAX_ARTIFACT_BYTES { return Err(fault(400, "workspace_artifact_too_large")); }
    Ok(content)
}
