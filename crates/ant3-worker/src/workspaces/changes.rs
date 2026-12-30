//! Coordinate writes to the default device workspace. Registered projects
//! have their own working directories.
use super::*;
use ant3::Error;
use ant3_plugin_host::WriteGuard;
use std::collections::BTreeMap;
use std::sync::{
    Arc, LazyLock, Mutex, Weak,
    atomic::{AtomicBool, Ordering},
};

fn error(e: Fault) -> Error {
    Error::new(e.1)
}

pub(crate) struct FileChange {
    _lock: WriteGuard,
    _capture: CaptureGuard,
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
        let capture = CaptureGuard::start(root);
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
            _capture: capture,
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

// Detect overlapping in-process writes. A shared workspace snapshot cannot
// attribute changes to one command when another writer overlaps it.
static CAPTURES: LazyLock<Mutex<BTreeMap<PathBuf, Vec<Weak<AtomicBool>>>>> =
    LazyLock::new(Default::default);
struct CaptureGuard {
    root: PathBuf,
    overlap: Arc<AtomicBool>,
}
impl CaptureGuard {
    fn start(root: &Path) -> Self {
        let overlap = Arc::new(AtomicBool::new(false));
        let mut captures = CAPTURES.lock().unwrap_or_else(|e| e.into_inner());
        let active = captures.entry(root.to_owned()).or_default();
        active.retain(|previous| {
            if let Some(previous) = previous.upgrade() {
                previous.store(true, Ordering::Relaxed);
                overlap.store(true, Ordering::Relaxed);
                true
            } else {
                false
            }
        });
        active.push(Arc::downgrade(&overlap));
        Self {
            root: root.to_owned(),
            overlap,
        }
    }
    fn overlapped(&self) -> bool {
        self.overlap.load(Ordering::Relaxed)
    }
}
impl Drop for CaptureGuard {
    fn drop(&mut self) {
        let mut captures = CAPTURES.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(active) = captures.get_mut(&self.root) {
            active.retain(|other| {
                !other.ptr_eq(&Arc::downgrade(&self.overlap)) && other.strong_count() > 0
            });
            if active.is_empty() {
                captures.remove(&self.root);
            }
        }
    }
}

// Bounded observations of the default workspace. Private temporary files, dependency
// trees and symlinks are excluded. An unavailable snapshot never blocks a command.
const MAX_SNAPSHOT_ENTRIES: usize = 4096;
const MAX_SNAPSHOT_BYTES: usize = 64 * 1024 * 1024;
#[derive(Default)]
struct Snapshot {
    files: BTreeMap<String, Option<Arc<Vec<u8>>>>,
    stamps: BTreeMap<String, FileStamp>,
    complete: bool,
    limited: bool,
}
#[derive(PartialEq, Eq)]
struct FileStamp {
    len: u64,
    modified: std::time::SystemTime,
    #[cfg(unix)]
    identity: (u64, u64, i64, i64),
}

impl FileStamp {
    fn read(meta: &fs::Metadata) -> Option<Self> {
        #[cfg(unix)]
        use std::os::unix::fs::MetadataExt;
        Some(Self {
            len: meta.len(),
            modified: meta.modified().ok()?,
            #[cfg(unix)]
            identity: (meta.dev(), meta.ino(), meta.ctime(), meta.ctime_nsec()),
        })
    }
}

impl Snapshot {
    fn read(root: &Path, before: Option<&Self>) -> PResult<Self> {
        let mut snapshot = Self {
            complete: true,
            ..Default::default()
        };
        let mut directories = vec![root.to_owned()];
        let mut entries = 0;
        let mut remaining = MAX_SNAPSHOT_BYTES;
        while let Some(directory) = directories.pop() {
            for entry in fs::read_dir(directory).map_err(io)? {
                let entry = entry.map_err(io)?;
                entries += 1;
                if entries > MAX_SNAPSHOT_ENTRIES {
                    snapshot.complete = false;
                    snapshot.limited = true;
                    return Ok(snapshot);
                }
                let path = entry.path();
                let kind = entry.file_type().map_err(io)?;
                if kind.is_dir() {
                    if !entry.file_name().eq_ignore_ascii_case(".tmp")
                        && !ant3_plugin_api::environment::skip_directory(&path)
                    {
                        directories.push(path);
                    }
                    continue;
                }
                let Some(name) = path
                    .strip_prefix(root)
                    .ok()
                    .and_then(Path::to_str)
                    .filter(|name| relative(name).is_ok())
                else {
                    continue;
                };
                if !kind.is_file() {
                    snapshot
                        .files
                        .insert(name.replace(std::path::MAIN_SEPARATOR, "/"), None);
                    continue;
                }
                let name = name.replace(std::path::MAIN_SEPARATOR, "/");
                let metadata = entry.metadata().map_err(io)?;
                let size = metadata.len();
                let stamp = FileStamp::read(&metadata);
                if let Some(before) = before
                    && stamp.as_ref().is_some_and(|stamp| before.stamps.get(&name) == Some(stamp))
                    && let Some(contents) = before.files.get(&name)
                {
                    snapshot.files.insert(name, contents.clone());
                    continue;
                }
                let contents = if size <= MAX_BYTES as u64 && size <= remaining as u64 {
                    let mut bytes = Vec::new();
                    fs::File::open(&path)
                        .map_err(io)?
                        .take(size + 1)
                        .read_to_end(&mut bytes)
                        .map_err(io)?;
                    if bytes.len() as u64 == size {
                        remaining -= bytes.len();
                        Some(Arc::new(bytes))
                    } else {
                        snapshot.limited = true;
                        None
                    }
                } else {
                    snapshot.limited = true;
                    None
                };
                if let Some(stamp) = stamp {
                    snapshot.stamps.insert(name.clone(), stamp);
                }
                snapshot.files.insert(name, contents);
            }
        }
        Ok(snapshot)
    }
}

pub(crate) struct CommandChange {
    temporary: PathBuf,
    store: Host,
    run: String,
    root: PathBuf,
    _lock: WriteGuard,
    capture: CaptureGuard,
    before: Option<Snapshot>,
}
impl CommandChange {
    pub async fn start(
        store: &Host,
        delivery: &str,
        root: &Path,
        cancel: ant3::CancellationToken,
    ) -> ant3::Result<Option<Self>> {
        if store.workspace_root().as_deref().ok() != Some(root) {
            return Ok(None);
        }
        let run = delivery.split(":resume:").next().unwrap();
        let instance = store.workspace_instance_for_run(run).map_err(error)?;
        let temporary =
            resolved(root, &temporary_path(store, &instance).map_err(error)?).map_err(error)?;
        fs::create_dir_all(&temporary).map_err(io).map_err(error)?;
        let lock_root = root.to_owned();
        let cancel_for_lock = cancel.clone();
        let lock = tokio::task::spawn_blocking(move || {
            WriteGuard::wait_workspace_bounded(
                lock_root,
                std::time::Duration::from_secs(15),
                || cancel_for_lock.is_cancelled(),
            )
        })
        .await
        .map_err(|_| error(fault(500, "workspace_lock_unavailable")))?
        .map_err(|code| {
            let status = if code == "cancelled" { 499 } else { 409 };
            error(fault(status, code))
        })?;
        let capture = CaptureGuard::start(root);
        let root = root.to_owned();
        let scan_root = root.clone();
        let before = if capture.overlapped() {
            None
        } else {
            tokio::task::spawn_blocking(move || Snapshot::read(&scan_root, None))
                .await
                .ok()
                .and_then(|r| r.ok())
        };
        Ok(Some(Self {
            temporary,
            store: store.clone(),
            run: run.into(),
            root,
            _lock: lock,
            capture,
            before,
        }))
    }

    pub fn set_temp(&self, command: &mut tokio::process::Command) {
        command.env("ANT3_WORKSPACE", &self.root);
        for key in ["TMPDIR", "TMP", "TEMP"] {
            command.env(key, &self.temporary);
        }
    }

    fn tracking_failure(&self, reason: &str) {
        let _ = self.store.record(
            "workspace.tracking_failed",
            &self.run,
            json!({"error":reason}),
        );
    }

    // Never convert an executed command into a retryable failure because the
    // history observation could not be recorded.
    pub async fn finish(self) -> bool {
        tokio::task::spawn_blocking(move || {
            let mut observed = false;
            if self.capture.overlapped() {
                self.tracking_failure("overlapping_workspace_writes");
                return observed;
            }
            let Some(before) = &self.before else {
                self.tracking_failure("workspace_snapshot_unavailable");
                return observed;
            };
            let Ok(after) = Snapshot::read(&self.root, Some(before)) else {
                self.tracking_failure("workspace_snapshot_unavailable");
                return observed;
            };
            if self.capture.overlapped() {
                self.tracking_failure("overlapping_workspace_writes");
                return observed;
            }
            if before.limited || after.limited {
                self.tracking_failure("workspace_snapshot_limited");
            }
            for (path, bytes) in &after.files {
                let Some(bytes) = bytes else {
                    continue;
                };
                let old = match before.files.get(path) {
                    Some(Some(old)) if Arc::ptr_eq(old, bytes) || old == bytes => continue,
                    Some(Some(old)) => Some(old.as_slice()),
                    Some(None) => continue,
                    None if before.complete => None,
                    None => continue,
                };
                if self.capture.overlapped() {
                    self.tracking_failure("overlapping_workspace_writes");
                    return observed;
                }
                observed = true;
                if self
                    .store
                    .record_workspace_change(&self.run, path, old, Some(&digest(bytes.as_slice())))
                    .is_err()
                {
                    self.tracking_failure("workspace_history_write_failed");
                }
            }
            for (path, old) in &before.files {
                if let Some(old) = old
                    && !after.files.contains_key(path)
                    && resolved(&self.root, path).is_ok_and(|p| matches!(p.try_exists(), Ok(false)))
                {
                    if self.capture.overlapped() {
                        self.tracking_failure("overlapping_workspace_writes");
                        return observed;
                    }
                    observed = true;
                    if self
                        .store
                        .record_workspace_change(&self.run, path, Some(old.as_slice()), None)
                        .is_err()
                    {
                        self.tracking_failure("workspace_history_write_failed");
                    }
                }
            }
            observed
        })
        .await
        .unwrap_or(false)
    }
}
