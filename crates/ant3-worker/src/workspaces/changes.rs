//! Coordinate writes to the default device workspace. Registered projects
//! and private, unclaimed instances have their own working directories.
use super::*;
use ant3::Error;
use std::collections::BTreeMap;

fn error(e: Fault) -> Error {
    Error::new(e.1)
}

use ant3_platform::workspaces::{WriteGuard, WriteKey, file_digest};

pub(crate) struct FileChange {
    _lock: WriteGuard,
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
        let lock = WriteGuard::try_file(target.clone())?;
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

#[derive(Clone, PartialEq, Eq)]
struct Stamp {
    dir: bool,
    size: u64,
    modified: std::time::SystemTime,
    #[cfg(unix)]
    identity: (u64, i64, i64),
}
fn stamp(path: &Path) -> PResult<Option<Stamp>> {
    #[cfg(unix)]
    use std::os::unix::fs::MetadataExt;
    let m = match fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(io(e)),
    };
    if !m.is_file() && !m.is_dir() {
        return Err(fault(409, "workspace_file_invalid"));
    }
    Ok(Some(Stamp {
        dir: m.is_dir(),
        size: m.len(),
        modified: m.modified().map_err(io)?,
        #[cfg(unix)]
        identity: (m.ino(), m.ctime(), m.ctime_nsec()),
    }))
}
type Tree = BTreeMap<PathBuf, Stamp>;

fn scan(root: &Path, private: bool) -> PResult<Tree> {
    if !root.is_dir() || root.is_symlink() {
        return Err(fault(409, "workspace_directory_invalid"));
    }
    let mut files = Tree::new();
    let entries = walkdir::WalkDir::new(root)
        .follow_root_links(false)
        .min_depth(1)
        .into_iter()
        .filter_entry(|e| e.depth() != 1 || !e.file_name().eq_ignore_ascii_case(".tmp"));
    for entry in entries {
        let entry = match entry {
            Ok(e) => e,
            Err(e)
                if e.io_error()
                    .is_some_and(|e| e.kind() == std::io::ErrorKind::NotFound) =>
            {
                continue;
            }
            Err(_) => return Err(fault(500, "workspace_scan_failed")),
        };
        if !entry.file_type().is_file() && !entry.file_type().is_dir() {
            // A link replacing a regular file must never be treated as a deletion.
            if private {
                return Err(fault(409, "workspace_file_invalid"));
            }
            continue;
        }
        let path = entry.path().strip_prefix(root).unwrap();
        if let Some(meta) = stamp(entry.path())? {
            files.insert(path.to_owned(), meta);
        }
    }
    Ok(files)
}

// One private working tree per active command. Reuse unchanged copies between
// consecutive calls, including the directory held open by an ACP session.
#[derive(Clone, Default)]
pub(crate) struct CommandCache(std::sync::Arc<std::sync::Mutex<Option<Snapshot>>>);
struct Snapshot {
    _dir: tempfile::TempDir,
    view: PathBuf,
    source: Tree,
    baseline: Tree,
}

impl Snapshot {
    fn new() -> PResult<Self> {
        let dir = tempfile::tempdir().map_err(io)?;
        let view = dir.path().canonicalize().map_err(io)?;
        Ok(Self {
            _dir: dir,
            view,
            source: Tree::new(),
            baseline: Tree::new(),
        })
    }

    fn refresh(&mut self, root: &Path) -> PResult<()> {
        let mut source = scan(root, false)?;
        let prior = scan(&self.view, true)?;
        for (path, meta) in prior.iter().rev() {
            if source.get(path).is_some_and(|s| s.dir == meta.dir) {
                continue;
            }
            let target = self.view.join(path);
            if meta.dir {
                fs::remove_dir(target)
            } else {
                fs::remove_file(target)
            }
            .map_err(io)?;
        }
        let mut baseline = Tree::new();
        for (path, meta) in &source {
            let dest = self.view.join(path);
            if meta.dir {
                fs::create_dir_all(&dest).map_err(io)?;
            } else if self.source.get(path) != Some(meta)
                || prior.get(path) != self.baseline.get(path)
                || !prior.contains_key(path)
            {
                // Replace the copy instead of following a hard link created by a command.
                if prior.get(path).is_some_and(|m| !m.dir) {
                    fs::remove_file(&dest).map_err(io)?;
                }
                match fs::copy(root.join(path), &dest) {
                    Ok(_) => (),
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                    Err(e) => return Err(io(e)),
                }
            }
            baseline.insert(
                path.clone(),
                stamp(&dest)?.ok_or_else(|| fault(500, "workspace_snapshot_failed"))?,
            );
        }
        source.retain(|path, _| baseline.contains_key(path));
        self.source = source;
        self.baseline = baseline;
        Ok(())
    }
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
        let scratch = scratch(&task)?;
        let actual = resolved(&root, &scratch)?;
        fs::create_dir_all(&actual).map_err(io)?;
        let mut snapshot = match self.0.lock().unwrap_or_else(|e| e.into_inner()).take() {
            Some(snapshot) => snapshot,
            None => Snapshot::new()?,
        };
        snapshot.refresh(&root)?;
        let temporary = snapshot.view.join(&scratch);
        let parent = resolved(&snapshot.view, ".tmp")?;
        fs::create_dir_all(parent).map_err(io)?;
        if !temporary.is_symlink() {
            #[cfg(unix)]
            std::os::unix::fs::symlink(&actual, &temporary).map_err(io)?;
            #[cfg(windows)]
            std::os::windows::fs::symlink_dir(&actual, &temporary).map_err(io)?;
        }
        if fs::read_link(&temporary).map_err(io)? != actual {
            return Err(fault(409, "private_workspace_path"));
        }
        Ok(CommandChange {
            temporary,
            store,
            run,
            root,
            snapshot,
            cache: self,
        })
    }
}

pub(crate) struct CommandChange {
    temporary: PathBuf,
    store: Store,
    run: String,
    root: PathBuf,
    snapshot: Snapshot,
    cache: CommandCache,
}

impl CommandChange {
    pub fn view(&self) -> &Path {
        &self.snapshot.view
    }
    pub fn set_temp(&self, command: &mut tokio::process::Command) {
        command.env("ANT3_WORKSPACE", self.view());
        for key in ["TMPDIR", "TMP", "TEMP"] {
            command.env(key, &self.temporary);
        }
    }

    fn merge_file(&self, path: &Path, exists: bool) -> PResult<Option<Value>> {
        let name = path
            .to_str()
            .ok_or_else(|| fault(400, "invalid_workspace_path"))?
            .replace(std::path::MAIN_SEPARATOR, "/");
        let live = resolved(&self.root, &name)?;
        let candidate = resolved(self.view(), &name)?;
        let _guard = WriteGuard::wait(WriteKey::File(live.clone()));
        let before = self.snapshot.source.get(path);
        let current = stamp(&live)?;
        let hash = if exists {
            Some(file_digest(fs::File::open(&candidate).map_err(io)?)?)
        } else {
            None
        };
        if current.as_ref() != before {
            if current.is_none() && !exists {
                return Ok(None);
            }
            if current.as_ref().is_some_and(|s| !s.dir)
                && exists
                && Some(file_digest(fs::File::open(&live).map_err(io)?)?) == hash
            {
                return Ok(None);
            }
            let mut saved = None;
            if exists {
                let mut copy = PathBuf::from(id("conflict"));
                if let Some(ext) = path.extension() {
                    copy.set_extension(ext);
                }
                let target = self.root.join(&copy);
                install(&candidate, &target, false)?;
                let copy = copy.to_string_lossy().into_owned();
                self.store
                    .record_workspace_change(&self.run, &copy, None, hash.as_deref())?;
                saved = Some(copy);
            }
            return Ok(Some(json!({"path":name,"saved_as":saved})));
        }
        let old = if current.is_some() {
            Some(fs::read(&live).map_err(io)?)
        } else {
            None
        };
        if exists {
            install(&candidate, &live, current.is_some())?;
        } else {
            fs::remove_file(&live).map_err(io)?;
        }
        self.store
            .record_workspace_change(&self.run, &name, old.as_deref(), hash.as_deref())?;
        Ok(None)
    }

    fn commit(self) -> PResult<Vec<Value>> {
        let current = scan(self.view(), true)?;
        if current.iter().any(|(p, m)| {
            self.snapshot
                .baseline
                .get(p)
                .is_some_and(|old| old.dir != m.dir)
        }) {
            return Err(fault(409, "workspace_file_type_changed"));
        }
        let mut conflicts = Vec::new();
        for (path, meta) in &current {
            if meta.dir && !self.snapshot.baseline.contains_key(path) {
                let dir = resolved(
                    &self.root,
                    path.to_str()
                        .ok_or_else(|| fault(400, "invalid_workspace_path"))?,
                )?;
                fs::create_dir_all(dir).map_err(io)?;
            }
        }
        for (path, meta) in &current {
            if !meta.dir
                && self.snapshot.baseline.get(path) != Some(meta)
                && let Some(conflict) = self.merge_file(path, true)?
            {
                conflicts.push(conflict);
            }
        }
        for (path, meta) in self.snapshot.baseline.iter().rev() {
            if current.contains_key(path) {
                continue;
            }
            if meta.dir {
                let dir = resolved(
                    &self.root,
                    path.to_str()
                        .ok_or_else(|| fault(400, "invalid_workspace_path"))?,
                )?;
                if let Err(e) = fs::remove_dir(dir)
                    && !matches!(
                        e.kind(),
                        std::io::ErrorKind::NotFound | std::io::ErrorKind::DirectoryNotEmpty
                    )
                {
                    return Err(io(e));
                }
            } else if let Some(conflict) = self.merge_file(path, false)? {
                conflicts.push(conflict);
            }
        }
        *self.cache.0.lock().unwrap_or_else(|e| e.into_inner()) = Some(self.snapshot);
        Ok(conflicts)
    }
    pub async fn finish(self) -> ant3::Result<()> {
        let store = self.store.clone();
        let run = self.run.clone();
        let conflicts = tokio::task::spawn_blocking(move || self.commit())
            .await
            .map_err(|_| Error::new("workspace_scan_failed"))?
            .map_err(error)?;
        if !conflicts.is_empty() {
            store
                .record(
                    "workspace.edit_conflict",
                    &run,
                    json!({"conflicts":conflicts}),
                )
                .map_err(error)?;
            return Err(Error::new("edit_conflict").explain("Command completed. Other changes merged. Review the live files and saved copies before retrying.",json!({"conflicts":conflicts})));
        }
        Ok(())
    }
}

fn install(source: &Path, dest: &Path, replace: bool) -> PResult<()> {
    let parent = dest
        .parent()
        .ok_or_else(|| fault(400, "invalid_workspace_path"))?;
    fs::create_dir_all(parent).map_err(io)?;
    let temp = tempfile::NamedTempFile::new_in(parent).map_err(io)?;
    fs::copy(source, temp.path()).map_err(io)?;
    if replace {
        temp.persist(dest)
    } else {
        temp.persist_noclobber(dest)
    }
    .map_err(|e| io(e.error))?;
    Ok(())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use ant3::{CancellationToken, Context, Tool};
    use ant3_platform::{
        board::PublishInput,
        domain::{AntKind, Protocol},
    };

    fn claim(store: &Store, key: &str) -> (String, Context) {
        let task = store
            .publish_board_task(
                &PublishInput {
                    title: key.into(),
                    instructions: "work with files".into(),
                    acceptance: "check files".into(),
                    verification: None,
                    energy_budget: None,
                },
                key,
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
        (
            task.into(),
            Context {
                run_id: "model".into(),
                event_id: run.into(),
                source: "platform".into(),
                task: "files".into(),
                original_text: String::new(),
                metadata: Value::Null,
            },
        )
    }

    #[tokio::test]
    async fn parallel_tasks_merge_only_their_files_and_keep_both_conflicting_versions() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::memory().unwrap();
        store.set_workspace_root(dir.path()).unwrap();
        store.seed_builtin_presets(&Protocol::Demo).unwrap();
        let root = store.workspace_root().unwrap();
        let (a, ctx_a) = claim(&store, "first");
        let (b, ctx_b) = claim(&store, "second");
        fs::write(root.join("shared.txt"), "base").unwrap();
        fs::write(root.join("keep.txt"), "old").unwrap();
        let signals = tempfile::tempdir().unwrap();
        // Neither command can exit until both have started. This fails on
        // device-wide serialization without depending on scheduler timing.
        let cmd = |name: &str, other: &str, extra: &str| {
            json!({"command":format!(r#"
            set -e
            test "$(cat shared.txt)" = base
            printf {name} > "$ANT3_WORKSPACE/{name}.txt"
            printf {name} > shared.txt
            {extra}
            touch '{0}/{name}'
            until test -f '{0}/{other}'; do sleep 0.01; done
        "#,signals.path().display())})
        };
        let tool = |name| crate::local::LocalTool {
            name,
            store: store.clone(),
            workspace: root.clone(),
            shell_cwd: None,
            cache: Default::default(),
        };
        let shell = tool("bash");
        let actions = crate::actions::tools(&store, &ctx_a.event_id, root.clone());
        let exec = actions
            .iter()
            .find(|t| t.spec().name == "exec_command")
            .unwrap();
        let stdin = actions
            .iter()
            .find(|t| t.spec().name == "write_stdin")
            .unwrap();
        let cancel = CancellationToken::new();
        let mut args = cmd("a", "b", "rm keep.txt");
        args["background"] = json!(true);
        let background = exec.execute(&ctx_a, args, cancel.clone()).await.unwrap();
        let session = background.content["session_id"].as_str().unwrap();
        let second = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            shell.execute(
                &ctx_b,
                cmd("b", "a", "printf updated > keep.txt"),
                cancel.clone(),
            ),
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(second.content["exit_code"], 0);
        assert!(!root.join("a.txt").exists());
        let conflict = stdin
            .execute(
                &ctx_a,
                json!({"session_id":session,"yield_ms":5000}),
                cancel.clone(),
            )
            .await
            .err()
            .unwrap();
        assert_eq!(conflict.code, "edit_conflict");
        let conflicts = conflict.details["conflicts"].as_array().unwrap();
        assert_eq!(conflicts.len(), 2);
        let copy = conflicts
            .iter()
            .find(|v| v["path"] == "shared.txt")
            .unwrap()["saved_as"]
            .as_str()
            .unwrap();
        assert_eq!(fs::read(root.join(copy)).unwrap(), b"a");
        assert_eq!(fs::read(root.join("shared.txt")).unwrap(), b"b");
        assert_eq!(fs::read(root.join("keep.txt")).unwrap(), b"updated");
        for (name, owner) in [
            ("a.txt", &a),
            ("b.txt", &b),
            ("shared.txt", &b),
            ("keep.txt", &b),
            (copy, &a),
        ] {
            let changes = store.workspace_changes(None, Some(name), None).unwrap();
            assert_eq!(changes["changes"].as_array().unwrap().len(), 1);
            assert_eq!(changes["changes"][0]["task_id"], *owner);
        }
        let result = shell
            .execute(&ctx_b, json!({"command":"cat a.txt > seen"}), cancel)
            .await
            .unwrap();
        assert_eq!(result.content["exit_code"], 0);
        assert_eq!(fs::read(root.join("seen")).unwrap(), b"a");
    }

    #[tokio::test]
    async fn commands_share_files_with_resumed_writes_and_keep_binary_preimages() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::memory().unwrap();
        store.set_workspace_root(dir.path()).unwrap();
        let root = store.workspace_root().unwrap();
        store.seed_builtin_presets(&Protocol::Demo).unwrap();
        let (task, mut ctx) = claim(&store, "files");
        let task = task.as_str();
        let run = ctx.event_id.clone();
        let run = run.as_str();
        let instance = store.workspace_instance_for_run(run).unwrap();
        let instance = instance.as_str();
        let hint = guidance(&store, instance, &root).unwrap();
        let tmp = format!(".tmp/task-{task}");
        assert!(hint.contains(&tmp) && root.join(tmp).is_dir());
        assert!(!root.join(".ant3").exists());
        ctx.event_id = Store::run_delivery_id(run, 1);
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
        write
            .execute(
                &ctx,
                json!({"path":"two","content":"parallel"}),
                cancel.clone(),
            )
            .await
            .unwrap();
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
