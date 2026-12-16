//! Coordinate writes to the default device workspace. Registered projects
//! and private, unclaimed instances have their own working directories.
use super::*;
use ant3::Error;
use ant3_platform::workspaces::{WriteGuard, file_digest};
use std::collections::BTreeMap;

fn error(e: Fault) -> Error {
    Error::new(e.1)
}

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

// Inspect only the files a command explicitly declares. Never enumerate the
// workspace, hold a write lock during a process, or write back command output.
const MAX_TRACKED_FILES: usize = 32;
pub(crate) fn tracking_schema() -> Value {
    json!({"type":"array","maxItems":MAX_TRACKED_FILES,
        "items":{"type":"string","minLength":1,"maxLength":512},
        "description":"Optional regular files this call intends to change, relative to ANT3_WORKSPACE. Track history only, no locking or rollback. Omit for read-only commands, scratch and external projects."})
}

pub(crate) struct CommandChange {
    temporary: PathBuf,
    store: Store,
    run: String,
    root: PathBuf,
    before: BTreeMap<String, Option<Vec<u8>>>,
}
impl CommandChange {
    pub async fn start(
        store: &Store,
        delivery: &str,
        root: &Path,
        paths: &Value,
    ) -> ant3::Result<Option<Self>> {
        if store.workspace_root().as_deref().ok() != Some(root) {
            return Ok(None);
        }
        let run = delivery.split(":resume:").next().unwrap();
        let instance = store.workspace_instance_for_run(run).map_err(error)?;
        let (task, _) = store
            .workspace_owner(&instance)
            .map_err(error)?
            .ok_or_else(|| Error::new("board_claim_required"))?;
        let temporary = resolved(root, &scratch(&task).map_err(error)?).map_err(error)?;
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
            .ok_or_else(|| Error::new("invalid_track_paths"))?
            .clone();
        tokio::task::spawn_blocking(move || {
            let mut remaining = MAX_ARTIFACT_BYTES;
            for value in paths {
                let path = value
                    .as_str()
                    .ok_or_else(|| fault(400, "invalid_track_paths"))?;
                let path = relative(path)?;
                if path.as_os_str().is_empty()
                    || path
                        .iter()
                        .next()
                        .is_some_and(|s| s.eq_ignore_ascii_case(".tmp"))
                {
                    return Err(fault(400, "invalid_track_paths"));
                }
                let name = path
                    .to_string_lossy()
                    .replace(std::path::MAIN_SEPARATOR, "/");
                if change.before.contains_key(&name) {
                    continue;
                }
                let file = resolved(&change.root, &name)?;
                let old = if file.try_exists().map_err(io)? {
                    if file.metadata().map_err(io)?.len() > remaining as u64 {
                        return Err(fault(400, "workspace_artifact_too_large"));
                    }
                    let bytes = read_publication(&file)?;
                    remaining = remaining
                        .checked_sub(bytes.len())
                        .ok_or_else(|| fault(400, "workspace_artifact_too_large"))?;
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
        .map_err(error)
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
    async fn parallel_commands_see_live_writes_before_either_command_finishes() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::memory().unwrap();
        store.set_workspace_root(dir.path()).unwrap();
        store.seed_builtin_presets(&Protocol::Demo).unwrap();
        let root = store.workspace_root().unwrap();
        let (a, ctx_a) = claim(&store, "first");
        let (b, ctx_b) = claim(&store, "second");
        let actions = crate::actions::tools(&store, &ctx_a.event_id, root.clone());
        let get = |name: &str| actions.iter().find(|t| t.spec().name == name).unwrap();
        let shell = crate::local::LocalTool {
            name: "bash",
            store: store.clone(),
            workspace: root.clone(),
            shell_cwd: None,
        };
        let cancel = CancellationToken::new();
        let background = get("exec_command")
            .execute(
                &ctx_a,
                json!({
                    "command":r#"set -e
                printf '%s' "$PWD" > a.txt
                printf '%s' "$TMPDIR" > tmp-a
                touch started
                until test -e b.txt; do sleep 0.01; done
                cat b.txt > seen"#,
                    "background":true,"track_paths":["a.txt","seen"]
                }),
                cancel.clone(),
            )
            .await
            .unwrap();
        let session = background.content["session_id"].as_str().unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(3), async {
            while !root.join("started").exists() {
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("background writes must reach the real root before polling");
        assert_eq!(
            fs::read_to_string(root.join("a.txt")).unwrap(),
            root.to_str().unwrap()
        );
        assert_eq!(
            fs::read_to_string(root.join("tmp-a")).unwrap(),
            root.join(scratch(&a).unwrap()).to_str().unwrap()
        );
        let result = shell
            .execute(
                &ctx_b,
                json!({"command":r#"set -e
            test "$PWD" = "$ANT3_WORKSPACE"
            test "$(cat a.txt)" = "$PWD"
            printf '%s' "$TMPDIR" > b.txt"#,"track_paths":["b.txt"]}),
                cancel.clone(),
            )
            .await
            .unwrap();
        assert_eq!(result.content["exit_code"], 0);
        let done = get("write_stdin")
            .execute(
                &ctx_a,
                json!({"session_id":session,"yield_ms":3000}),
                cancel,
            )
            .await
            .unwrap();
        assert_eq!(done.content["exit_code"], 0);
        assert_eq!(
            fs::read_to_string(root.join("seen")).unwrap(),
            root.join(scratch(&b).unwrap()).to_str().unwrap()
        );
        for (path, owner) in [("a.txt", &a), ("b.txt", &b), ("seen", &a)] {
            let log = store.workspace_changes(None, Some(path), None).unwrap();
            assert_eq!(log["changes"].as_array().unwrap().len(), 1);
            assert_eq!(log["changes"][0]["task_id"], *owner);
        }
        assert_eq!(
            store
                .workspace_changes(None, Some("started"), None)
                .unwrap()["changes"],
            json!([])
        );
    }

    #[tokio::test]
    async fn shell_tracks_only_requested_regular_files_without_walking_or_replaying() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::memory().unwrap();
        store.set_workspace_root(dir.path()).unwrap();
        store.seed_builtin_presets(&Protocol::Demo).unwrap();
        let root = store.workspace_root().unwrap();
        let (task, ctx) = claim(&store, "scope");
        let shell = crate::local::LocalTool {
            name: "bash",
            store: store.clone(),
            workspace: root.clone(),
            shell_cwd: None,
        };
        let cancel = CancellationToken::new();
        fs::write(root.join("existing"), "unchanged").unwrap();
        std::os::unix::fs::symlink("existing", root.join("link")).unwrap();
        for path in ["../outside", ".tmp/other", "link"] {
            let args = json!({"command":"touch bad","track_paths":[path]});
            assert!(shell.execute(&ctx, args, cancel.clone()).await.is_err());
        }
        assert!(!root.join("bad").exists());
        let result = shell
            .execute(
                &ctx,
                json!({"command":"printf raw > raw; printf logged > logged",
            "track_paths":["existing","logged","./logged"]}),
                cancel.clone(),
            )
            .await
            .unwrap();
        assert_eq!(result.content["exit_code"], 0);
        let result = shell
            .execute(&ctx, json!({"command":"cat raw > last"}), cancel)
            .await
            .unwrap();
        assert_eq!(result.content["exit_code"], 0);
        assert_eq!(fs::read(root.join("last")).unwrap(), b"raw");
        let log = store.workspace_changes(Some(&task), None, None).unwrap();
        assert_eq!(log["changes"].as_array().unwrap().len(), 1);
        assert_eq!(log["changes"][0]["path"], "logged");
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
        fs::write(root.join("binary"), [0, 255, 32]).unwrap();
        for cmd in [
            r#"test "$TMPDIR" = "$PWD/.tmp/task-$(basename "$TMPDIR" | cut -c6-)" && printf second > one && rm binary"#,
            "printf third > one",
        ] {
            let result = shell
                .execute(
                    &ctx,
                    json!({"command":cmd,"track_paths":["one","binary"]}),
                    cancel.clone(),
                )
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
