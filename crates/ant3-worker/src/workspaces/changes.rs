//! Coordinate writes to the default device workspace. Registered projects
//! have their own working directories.
use super::*;
use ant3::Error;
use ant3_plugin_host::WriteGuard;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

fn file_digest(mut file: fs::File) -> PResult<String> {
    let mut sha = Sha256::new();
    let mut buffer = [0; 65536];
    loop {
        let count = std::io::Read::read(&mut file, &mut buffer)
            .map_err(|_| fault(500, "workspace_io_error"))?;
        if count == 0 {
            break;
        }
        sha.update(&buffer[..count]);
    }
    Ok(format!(
        "sha256:{}",
        sha.finalize()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>()
    ))
}

fn error(e: Fault) -> Error {
    Error::new(e.1)
}

pub(crate) struct FileChange {
    _lock: WriteGuard,
    store: Host,
    run: String,
    path: String,
    previous: Option<Vec<u8>>,
}

impl FileChange {
    pub fn start(
        store: &Host,
        run: &str,
        root: &Path,
        path: &str,
        expected: Option<&str>,
    ) -> PResult<Option<Self>> {
        if store.workspace_root().as_deref().ok() != Some(root) {
            return Ok(None);
        }
        let instance = store.workspace_instance_for_run(run)?;
        check_scope(store, &instance, path)?;
        let target = resolved(root, path)?;
        let path = target
            .strip_prefix(root)
            .unwrap()
            .to_str()
            .ok_or_else(|| fault(400, "invalid_workspace_path"))?
            .replace('\\', "/");
        if path.starts_with(".tmp/") {
            return Ok(None);
        }
        let lock = WriteGuard::try_file(target.clone()).map_err(|code| fault(409, code))?;
        let previous = if target.try_exists().map_err(io)? {
            let Some(expected) = expected else {
                return Err(fault(409, "edit_conflict"));
            };
            let bytes = read_publication(&target)?;
            if digest(&bytes) != expected {
                return Err(fault(409, "edit_conflict"));
            }
            Some(bytes)
        } else {
            if expected.is_some() {
                return Err(fault(409, "edit_conflict"));
            }
            None
        };
        Ok(Some(Self {
            _lock: lock,
            store: store.clone(),
            run: run.into(),
            path,
            previous,
        }))
    }
    pub fn finish(self, hash: &str) -> PResult<()> {
        self.store.record_workspace_change(
            &self.run,
            &self.path,
            self.previous.as_deref(),
            Some(hash),
        )
    }
}

// Inspect only the files a command explicitly declares. Never enumerate the
// workspace, hold a write lock during a process, or write back command output.
const MAX_TRACKED_FILES: usize = 32;
pub(crate) struct CommandChange {
    temporary: PathBuf,
    store: Host,
    run: String,
    root: PathBuf,
    before: BTreeMap<String, Option<Vec<u8>>>,
}
impl CommandChange {
    pub async fn start(
        store: &Host,
        delivery: &str,
        root: &Path,
        paths: &Value,
    ) -> ant3::Result<Option<Self>> {
        if store.workspace_root().as_deref().ok() != Some(root) {
            return Ok(None);
        }
        let run = delivery.split(":resume:").next().unwrap();
        let instance = store.workspace_instance_for_run(run).map_err(error)?;
        let temporary =
            resolved(root, &temporary_path(store, &instance).map_err(error)?).map_err(error)?;
        fs::create_dir_all(&temporary).map_err(io).map_err(error)?;
        let mut change = Self {
            temporary,
            store: store.clone(),
            run: run.into(),
            root: root.into(),
            before: BTreeMap::new(),
        };
        if paths.is_null() {
            return Ok(Some(change));
        }
        let paths = paths
            .as_array()
            .filter(|v| v.len() <= MAX_TRACKED_FILES)
            .ok_or_else(|| {
                Error::new("invalid_track_paths").explain(
                    "track_paths must be a list of workspace-relative file paths. Omit it for external directories, read-only commands and scratch.",
                    json!({"field":"track_paths","max_items":MAX_TRACKED_FILES,"command_started":false}),
                )
            })?
            .clone();
        tokio::task::spawn_blocking(move || -> ant3::Result<Self> {
            let mut remaining = MAX_ARTIFACT_BYTES;
            for (index, value) in paths.into_iter().enumerate() {
                let invalid = |code: &str| {
                    Error::new(code).explain(
                        "track_paths must contain regular workspace-relative paths under ANT3_WORKSPACE. Omit it for external directories and scratch files.",
                        json!({"field":"track_paths","index":index,"command_started":false}),
                    )
                };
                let path = value
                    .as_str()
                    .ok_or_else(|| invalid("invalid_track_paths"))?;
                let path = relative(path).map_err(|e| invalid(&e.1))?;
                if path.as_os_str().is_empty()
                    || path
                        .iter()
                        .next()
                        .is_some_and(|s| s.eq_ignore_ascii_case(".tmp"))
                {
                    return Err(invalid("invalid_track_paths"));
                }
                let name = path
                    .to_string_lossy()
                    .replace(std::path::MAIN_SEPARATOR, "/");
                if change.before.contains_key(&name) {
                    continue;
                }
                let file = resolved(&change.root, &name).map_err(error)?;
                let old = if file.try_exists().map_err(io).map_err(error)? {
                    if file.metadata().map_err(io).map_err(error)?.len() > remaining as u64 {
                        return Err(Error::new("workspace_artifact_too_large"));
                    }
                    let bytes = read_publication(&file).map_err(error)?;
                    remaining = remaining
                        .checked_sub(bytes.len())
                        .ok_or_else(|| Error::new("workspace_artifact_too_large"))?;
                    Some(bytes)
                } else {
                    None
                };
                change.before.insert(name, old);
            }
            Ok(change)
        })
        .await
        .map_err(|_| Error::new("workspace_operation_failed"))?
        .map(Some)
    }

    pub fn set_temp(&self, command: &mut tokio::process::Command) {
        command.env("ANT3_WORKSPACE", &self.root);
        for key in ["TMPDIR", "TMP", "TEMP"] {
            command.env(key, &self.temporary);
        }
    }

    // A tracking failure must not turn an already-executed command into a
    // failed call that the agent might repeat.
    pub async fn finish(self) {
        if self.before.is_empty() {
            return;
        }
        let _ = tokio::task::spawn_blocking(move || {
            for (path, old) in self.before {
                let record = || -> PResult<()> {
                    let file = resolved(&self.root, &path)?;
                    let hash = if file.try_exists().map_err(io)? {
                        if !file.is_file() {
                            return Err(fault(400, "workspace_file_invalid"));
                        }
                        Some(file_digest(fs::File::open(file).map_err(io)?)?)
                    } else {
                        None
                    };
                    self.store.record_workspace_change(
                        &self.run,
                        &path,
                        old.as_deref(),
                        hash.as_deref(),
                    )
                };
                if let Err(e) = record() {
                    let _ = self.store.record(
                        "workspace.tracking_failed",
                        &self.run,
                        json!({"path":path,"error":e.1}),
                    );
                }
            }
        })
        .await;
    }
}
