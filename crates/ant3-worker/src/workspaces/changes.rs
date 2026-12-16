//! Coordinate writes to the default device workspace. Registered projects
//! and private, unclaimed instances have their own working directories.
use super::*;
use ant3::Error;
use std::collections::BTreeMap;

fn error(e: Fault) -> Error {
    Error::new(e.1)
}

// A process can touch any filename. Don't hold SQLite transactions while
// waiting for commands, or block another writer behind an interactive session.
fn writer(root: &Path) -> PResult<fs::File> {
    let lock = resolved(root, ".tmp/writer.lock")?;
    fs::create_dir_all(lock.parent().unwrap()).map_err(io)?;
    let file = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(lock)
        .map_err(io)?;
    file.try_lock().map_err(|_| fault(409, "workspace_busy"))?;
    Ok(file)
}

pub(crate) struct FileChange {
    _lock: fs::File,
    store: Store,
    run: String,
    path: String,
    previous: Option<Vec<u8>>,
}

impl FileChange {
    pub fn start(
        store: &Store,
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
        let lock = writer(root)?;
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

#[derive(PartialEq, Eq)]
struct Stamp {
    size: u64,
    modified: std::time::SystemTime,
    #[cfg(unix)]
    identity: (u64, i64, i64),
}

fn scan(root: &Path) -> PResult<BTreeMap<PathBuf, Stamp>> {
    #[cfg(unix)]
    use std::os::unix::fs::MetadataExt;
    let mut files = BTreeMap::new();
    let entries = walkdir::WalkDir::new(root)
        .follow_root_links(false)
        .into_iter()
        .filter_entry(|e| e.depth() != 1 || !e.file_name().eq_ignore_ascii_case(".tmp"));
    for entry in entries {
        let entry = entry.map_err(|_| fault(500, "workspace_scan_failed"))?;
        if !entry.file_type().is_file() {
            continue;
        }
        let m = entry
            .metadata()
            .map_err(|_| fault(500, "workspace_scan_failed"))?;
        files.insert(
            entry.path().strip_prefix(root).unwrap().to_owned(),
            Stamp {
                size: m.len(),
                modified: m.modified().map_err(io)?,
                #[cfg(unix)]
                identity: (m.ino(), m.ctime(), m.ctime_nsec()),
            },
        );
    }
    Ok(files)
}

// Cache only for the life of the tool set. Unchanged files reuse their
// temporary copy across commands. No database write for unchanged files.
#[derive(Clone, Default)]
pub(crate) struct CommandCache(std::sync::Arc<std::sync::Mutex<Option<Snapshot>>>);
struct Snapshot {
    dir: tempfile::TempDir,
    files: BTreeMap<PathBuf, (Stamp, PathBuf)>,
}

impl CommandCache {
    pub async fn start(
        &self,
        store: &Store,
        run: &str,
        root: &Path,
    ) -> ant3::Result<Option<CommandChange>> {
        if store.workspace_root().as_deref().ok() != Some(root) {
            return Ok(None);
        }
        let store = store.clone();
        let run = run.split(":resume:").next().unwrap().to_string();
        let root = root.to_owned();
        let cache = self.clone();
        tokio::task::spawn_blocking(move || cache.capture(store, run, root))
            .await
            .map_err(|_| Error::new("workspace_snapshot_failed"))?
            .map(Some)
            .map_err(error)
    }

    fn capture(self, store: Store, run: String, root: PathBuf) -> PResult<CommandChange> {
        let instance = store.workspace_instance_for_run(&run)?;
        let (task, _) = store
            .workspace_owner(&instance)?
            .ok_or_else(|| fault(403, "board_claim_required"))?;
        let temporary = resolved(&root, &scratch(&task)?)?;
        fs::create_dir_all(&temporary).map_err(io)?;
        let lock = writer(&root)?;
        let files = scan(&root)?;
        let mut snapshot = match self.0.lock().unwrap_or_else(|e| e.into_inner()).take() {
            Some(old) => old,
            None => Snapshot {
                dir: tempfile::tempdir().map_err(io)?,
                files: BTreeMap::new(),
            },
        };
        snapshot.files.retain(|path, (stamp, copy)| {
            if files.get(path) == Some(stamp) {
                return true;
            }
            let _ = fs::remove_file(copy);
            false
        });
        for (path, stamp) in files {
            if snapshot.files.contains_key(&path) {
                continue;
            }
            let copy = snapshot.dir.path().join(id("file"));
            fs::copy(root.join(&path), &copy).map_err(io)?;
            snapshot.files.insert(path, (stamp, copy));
        }
        Ok(CommandChange {
            temporary,
            store,
            run,
            root,
            snapshot: Some(snapshot),
            cache: self,
            _lock: lock,
        })
    }
}

pub(crate) struct CommandChange {
    temporary: PathBuf,
    store: Store,
    run: String,
    root: PathBuf,
    snapshot: Option<Snapshot>,
    cache: CommandCache,
    _lock: fs::File,
}

impl CommandChange {
    pub fn set_temp(&self, command: &mut tokio::process::Command) {
        for key in ["TMPDIR", "TMP", "TEMP"] {
            command.env(key, &self.temporary);
        }
    }
    pub(crate) fn commit(&mut self) -> PResult<()> {
        let Some(snapshot) = self.snapshot.take() else {
            return Ok(());
        };
        let mut current = scan(&self.root)?;
        for (path, (stamp, copy)) in &snapshot.files {
            let new = current.remove(path);
            if new.as_ref() == Some(stamp) {
                continue;
            }
            let old = fs::read(copy).map_err(io)?;
            self.save(path, Some(&old), new.is_some())?;
        }
        for path in current.keys() {
            self.save(path, None, true)?;
        }
        *self.cache.0.lock().unwrap_or_else(|e| e.into_inner()) = Some(snapshot);
        Ok(())
    }
    fn save(&self, path: &Path, old: Option<&[u8]>, exists: bool) -> PResult<()> {
        let name = path
            .to_str()
            .ok_or_else(|| fault(400, "invalid_workspace_path"))?
            .replace(std::path::MAIN_SEPARATOR, "/");
        let hash = if exists {
            Some(ant3_platform::workspaces::file_digest(
                fs::File::open(self.root.join(path)).map_err(io)?,
            )?)
        } else {
            None
        };
        self.store
            .record_workspace_change(&self.run, &name, old, hash.as_deref())
    }
    pub async fn finish(mut self) -> ant3::Result<()> {
        tokio::task::spawn_blocking(move || self.commit())
            .await
            .map_err(|_| Error::new("workspace_scan_failed"))?
            .map_err(error)
    }
}
impl Drop for CommandChange {
    fn drop(&mut self) {
        if let Err(e) = self.commit() {
            eprintln!("workspace reconciliation failed: {e}");
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use ant3::{CancellationToken, Context, Tool};
    use ant3_platform::{
        board::PublishInput,
        domain::{AntKind, Protocol},
    };

    #[tokio::test]
    async fn commands_share_files_with_resumed_writes_and_keep_binary_preimages() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::memory().unwrap();
        store.set_workspace_root(dir.path()).unwrap();
        let root = store.workspace_root().unwrap();
        store.seed_builtin_presets(&Protocol::Demo).unwrap();
        let task = store
            .publish_board_task(
                &PublishInput {
                    title: "files".into(),
                    instructions: "work with files".into(),
                    acceptance: "check files".into(),
                    verification: None,
                    energy_budget: None,
                },
                "task",
            )
            .unwrap();
        let task = task["id"].as_str().unwrap();
        let (name, version) = AntKind::Worker.preset();
        store
            .provision_board_task(task, name, version, "test")
            .unwrap();
        let work = store.claim().unwrap().unwrap();
        let run = work["id"].as_str().unwrap();
        store.claim_board_task(run, task).unwrap();
        let instance = work["instance_id"].as_str().unwrap();
        let hint = guidance(&store, instance, &root).unwrap();
        let tmp = format!(".tmp/task-{task}");
        assert!(hint.contains(&tmp) && root.join(tmp).is_dir());
        assert!(!root.join(".ant3").exists());
        let ctx = Context {
            run_id: "model".into(),
            event_id: Store::run_delivery_id(run, 1),
            source: "platform".into(),
            task: "files".into(),
            original_text: String::new(),
            metadata: Value::Null,
        };
        let tool = |name| crate::local::LocalTool {
            name,
            store: store.clone(),
            workspace: root.clone(),
            shell_cwd: None,
            cache: Default::default(),
        };
        let write = tool("write");
        let shell = tool("bash");
        let cancel = CancellationToken::new();
        let first = write
            .execute(
                &ctx,
                json!({"path":"one","content":"first"}),
                cancel.clone(),
            )
            .await
            .unwrap();
        let external = CommandCache::default()
            .start(&store, run, &root)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            write
                .execute(&ctx, json!({"path":"two","content":"busy"}), cancel.clone())
                .await
                .err()
                .unwrap()
                .code,
            "workspace_busy"
        );
        external.finish().await.unwrap();
        fs::write(root.join("binary"), [0, 255, 32]).unwrap();
        for cmd in [
            r#"test "$TMPDIR" = "$PWD/.tmp/task-$(basename "$TMPDIR" | cut -c6-)" && printf second > one && rm binary"#,
            "printf third > one",
        ] {
            let result = shell
                .execute(&ctx, json!({"command":cmd}), cancel.clone())
                .await
                .unwrap();
            assert_eq!(result.content["exit_code"], 0);
        }
        let stale = json!({"path":"one","content":"bad","expected_digest":first.content["digest"]});
        assert_eq!(
            write.execute(&ctx, stale, cancel).await.err().unwrap().code,
            "edit_conflict"
        );
        assert_eq!(fs::read(root.join("one")).unwrap(), b"third");
        let changes = store
            .workspace_changes(Some(task), Some("one"), None)
            .unwrap();
        let changes = changes["changes"].as_array().unwrap();
        assert_eq!(changes.len(), 3);
        assert_eq!(
            store
                .workspace_previous_bytes(changes[0]["seq"].as_i64().unwrap())
                .unwrap(),
            b"second"
        );
        let deleted = store
            .workspace_changes(Some(task), Some("binary"), None)
            .unwrap();
        let seq = deleted["changes"][0]["seq"].as_i64().unwrap();
        assert_eq!(store.workspace_previous_bytes(seq).unwrap(), [0, 255, 32]);
    }
}
