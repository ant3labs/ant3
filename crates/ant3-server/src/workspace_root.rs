use ant3_platform::store::Store;
use rusqlite::OptionalExtension;
use std::path::{Path, PathBuf};

pub(super) fn prepare(store: &Store, data_dir: &Path) -> crate::ServerResult<PathBuf> {
    let setting: Option<String> = store.transaction(|tx| {
        Ok(tx
            .query_row(
                "SELECT json_extract(value,'$') FROM settings WHERE key='workspace_root'",
                [],
                |r| r.get(0),
            )
            .optional()?)
    })?;
    let home = std::env::home_dir();
    if let Some(setting) = setting {
        return configured(data_dir, home.as_deref(), &setting);
    }
    #[cfg(target_os = "macos")]
    if let Some(home) = home
        && data_dir == home.join("Library/Application Support/Ant3")
    {
        let root = prepare_macos(store, data_dir, &home)?;
        store.transaction(|tx| {
            tx.execute(
                "INSERT OR IGNORE INTO settings(key,value,updated_at)
                        VALUES('workspace_root',json_quote('~/.ant3'),unixepoch()*1000)",
                [],
            )?;
            Ok(())
        })?;
        return Ok(root);
    }
    Ok(data_dir.join("workspaces"))
}

/// Read or update this device's workspace without starting another daemon.
pub fn workspace_setting(data: &Path, path: Option<&Path>) -> crate::ServerResult<PathBuf> {
    use rusqlite::{Connection, OpenFlags};
    let db = Connection::open_with_flags(
        ant3_storage::database::path(data),
        OpenFlags::SQLITE_OPEN_READ_WRITE,
    )?;
    let home = std::env::home_dir();
    if let Some(path) = path {
        let value = path.to_str().ok_or("invalid workspace path")?;
        let root = configured(data, home.as_deref(), value)?;
        db.execute("INSERT INTO settings(key,value,updated_at) VALUES('workspace_root',json_quote(?),unixepoch()*1000)
            ON CONFLICT(key) DO UPDATE SET value=excluded.value,updated_at=excluded.updated_at",[value])?;
        return Ok(root);
    }
    let setting: Option<String> = db
        .query_row(
            "SELECT json_extract(value,'$') FROM settings WHERE key='workspace_root'",
            [],
            |r| r.get(0),
        )
        .optional()?;
    match setting {
        Some(value) => configured(data, home.as_deref(), &value),
        None => Ok(data.join("workspaces")),
    }
}

fn configured(data: &Path, home: Option<&Path>, value: &str) -> crate::ServerResult<PathBuf> {
    let path = Path::new(value);
    let root = match path.strip_prefix("~") {
        Ok(suffix) => home.ok_or("cannot resolve workspace home")?.join(suffix),
        Err(_) => path.to_owned(),
    };
    if !root.is_absolute() || root.is_symlink() {
        return Err("workspace_root must be an absolute directory or ~/path".into());
    }
    let root = root.canonicalize()?;
    let data = data.canonicalize()?;
    if !root.is_dir() || data.starts_with(&root) || root.join("ant3.db").exists() {
        return Err("workspace_root cannot expose the runtime database".into());
    }
    Ok(root)
}

#[cfg(any(target_os = "macos", all(test, unix)))]
fn prepare_macos(store: &Store, data: &Path, home: &Path) -> crate::ServerResult<PathBuf> {
    use std::{
        collections::HashSet,
        fs,
        os::unix::fs::{DirBuilderExt, symlink},
    };
    let root = home.join(".ant3");
    let old = data.join("workspaces");
    let nested = root.join("workspaces");
    if root.is_symlink()
        || ["ant3.db", "platform.sqlite", "daemon.lock", "token"]
            .iter()
            .any(|n| root.join(n).exists())
    {
        return Err(
            "~/.ant3 is redirected or contains daemon data. Set a separate workspace_root".into(),
        );
    }
    if old.is_symlink() {
        let target = fs::read_link(&old)?;
        if target == root && root.is_dir() {
            return Ok(root);
        }
        if target != nested || nested.is_symlink() {
            return Err("unexpected workspace symlink".into());
        }
    }
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&root)?;
    let source = if old.is_symlink() { &nested } else { &old };
    if source.try_exists()? {
        let owners = store.transaction(|tx| {
            let mut stmt = tx.prepare(
                "SELECT id FROM instances UNION SELECT 'agent_' || id FROM instances
                UNION SELECT 'task-' || id FROM board_tasks",
            )?;
            Ok(stmt
                .query_map([], |r| r.get::<_, String>(0))?
                .collect::<Result<HashSet<_>, _>>()?)
        })?;
        let mut folders = Vec::new();
        let mut moves = Vec::new();
        for item in fs::read_dir(source)? {
            let item = item?;
            if item.file_type()?.is_dir()
                && item
                    .file_name()
                    .to_str()
                    .is_some_and(|n| owners.contains(n))
            {
                for file in fs::read_dir(item.path())? {
                    moves.push(file?.path());
                }
                folders.push(item.path());
            } else {
                moves.push(item.path());
            }
        }
        // Preflight the complete move before touching an existing file. A restart
        // resumes from the remaining entries while the old link still points here.
        let mut names = HashSet::new();
        for from in &moves {
            let name = from.file_name().unwrap();
            let path = root.join(name);
            if path.try_exists()?
                || path.is_symlink()
                || !names.insert(name.to_string_lossy().to_lowercase())
            {
                return Err(format!("workspace migration conflict: {}", path.display()).into());
            }
        }
        for from in moves {
            fs::rename(&from, root.join(from.file_name().unwrap()))?;
        }
        for dir in folders {
            fs::remove_dir(dir)?;
        }
        fs::remove_dir(source)?;
    }
    let link = data.join(format!(".workspace-link-{}", uuid::Uuid::new_v4()));
    symlink(&root, &link)?;
    fs::rename(link, old)?;
    Ok(root)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::symlink;

    fn fixture() -> (PathBuf, PathBuf, PathBuf) {
        let home = std::env::temp_dir().join(format!("ant3-home-{}", uuid::Uuid::new_v4()));
        let data = home.join("Library/Application Support/Ant3");
        let root = home.join(".ant3");
        fs::create_dir_all(&data).unwrap();
        (home, data, root)
    }

    #[test]
    fn upgrades_nested_workspace_and_honors_database_overrides() {
        let (home, data, root) = fixture();
        let store = Store::open(&ant3_storage::database::path(&data)).unwrap();
        let nested = root.join("workspaces");
        fs::create_dir_all(nested.join(".tmp/task-1")).unwrap();
        store.publish_definition(serde_json::json!({"name":"writer","version":"1","purpose":"files","objective":"share evidence","instructions":"write files","protocol":"demo","plugins":[{"id":"platform.workspace","version":"1.0.0"}]})).unwrap();
        let agents = store
            .spawn(
                &ant3_platform::domain::Spawn {
                    preset_name: "writer".into(),
                    preset_version: "1".into(),
                    count: 2,
                },
                "agents",
            )
            .unwrap();
        let agent = agents["instance_ids"][0].as_str().unwrap();
        let legacy = format!("agent_{}", agents["instance_ids"][1].as_str().unwrap());
        fs::create_dir_all(nested.join(agent).join("project")).unwrap();
        fs::write(nested.join(agent).join("project/report"), "result").unwrap();
        fs::create_dir_all(nested.join(&legacy)).unwrap();
        fs::write(nested.join(legacy).join("draft"), "keep").unwrap();
        symlink(&nested, data.join("workspaces")).unwrap();
        assert_eq!(prepare_macos(&store, &data, &home).unwrap(), root);
        assert!(root.join(".tmp/task-1").is_dir());
        assert!(!nested.exists());
        assert_eq!(
            fs::read_to_string(root.join("project/report")).unwrap(),
            "result"
        );
        assert_eq!(fs::read_to_string(root.join("draft")).unwrap(), "keep");
        let other = home.join("Other Project");
        fs::create_dir(&other).unwrap();
        workspace_setting(&data, Some(&other)).unwrap();
        assert_eq!(
            workspace_setting(&data, None).unwrap(),
            other.canonicalize().unwrap()
        );
        assert!(workspace_setting(&data, Some(&data)).is_err());
        assert_eq!(
            prepare(&store, &data).unwrap(),
            other.canonicalize().unwrap()
        );
        assert!(configured(&data, Some(&home), "~").is_err());
        assert!(configured(&data, Some(&home), "relative").is_err());
        assert_eq!(
            configured(&data, Some(&home), "~/.ant3").unwrap(),
            root.canonicalize().unwrap()
        );
        fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn desktop_moves_only_workspace_and_preserves_old_paths_on_restart() {
        let (home, data, root) = fixture();
        let old = data.join("workspaces");
        fs::create_dir_all(old.join(".tmp/task-1")).unwrap();
        fs::write(old.join(".tmp/task-1/input"), "attachment").unwrap();
        fs::write(old.join("draft"), "original").unwrap();
        fs::write(data.join("ant3.db"), "database").unwrap();
        fs::write(data.join("token"), "token").unwrap();

        assert_eq!(
            prepare_macos(&Store::memory().unwrap(), &data, &home).unwrap(),
            root
        );
        assert_eq!(
            fs::read_to_string(root.join(".tmp/task-1/input")).unwrap(),
            "attachment"
        );
        assert_eq!(fs::read_to_string(root.join("draft")).unwrap(), "original");
        assert_eq!(
            fs::read_to_string(data.join("ant3.db")).unwrap(),
            "database"
        );
        assert_eq!(fs::read_to_string(data.join("token")).unwrap(), "token");
        assert!(!home.join(".ant3/ant3.db").exists());
        fs::write(root.join("draft"), "continued").unwrap();
        assert_eq!(
            prepare_macos(&Store::memory().unwrap(), &data, &home).unwrap(),
            root
        );
        assert_eq!(fs::read_to_string(old.join("draft")).unwrap(), "continued");
        fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn fresh_desktop_and_interrupted_migration_keep_custom_instances_isolated() {
        let (home, data, root) = fixture();
        let custom = home.join("custom");
        assert_eq!(
            prepare(&Store::memory().unwrap(), &custom).unwrap(),
            custom.join("workspaces")
        );
        assert!(!home.join(".ant3").exists());
        assert_eq!(
            prepare_macos(&Store::memory().unwrap(), &data, &home).unwrap(),
            root
        );
        assert!(root.is_dir());
        let old = data.join("workspaces");
        fs::remove_file(&old).unwrap();
        fs::write(root.join("draft"), "keep").unwrap();
        assert_eq!(
            prepare_macos(&Store::memory().unwrap(), &data, &home).unwrap(),
            root
        );
        assert_eq!(fs::read_to_string(old.join("draft")).unwrap(), "keep");
        fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn conflicting_workspaces_and_unexpected_links_are_not_overwritten() {
        let (home, data, root) = fixture();
        let old = data.join("workspaces");
        fs::create_dir_all(&old).unwrap();
        fs::create_dir_all(&root).unwrap();
        fs::write(old.join("draft"), "one").unwrap();
        fs::write(root.join("draft"), "two").unwrap();
        assert!(prepare_macos(&Store::memory().unwrap(), &data, &home).is_err());
        assert_eq!(fs::read_to_string(old.join("draft")).unwrap(), "one");
        assert_eq!(fs::read_to_string(root.join("draft")).unwrap(), "two");
        fs::rename(&old, data.join("original")).unwrap();
        symlink(&data, &old).unwrap();
        assert!(prepare_macos(&Store::memory().unwrap(), &data, &home).is_err());
        assert_eq!(fs::read_link(old).unwrap(), data);
        fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn empty_legacy_directory_does_not_replace_existing_workspace() {
        let (home, data, root) = fixture();
        let old = data.join("workspaces");
        fs::create_dir_all(&old).unwrap();
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("draft"), "keep").unwrap();
        assert_eq!(
            prepare_macos(&Store::memory().unwrap(), &data, &home).unwrap(),
            root
        );
        assert_eq!(fs::read_to_string(old.join("draft")).unwrap(), "keep");
        fs::remove_dir_all(home).unwrap();
    }
}
