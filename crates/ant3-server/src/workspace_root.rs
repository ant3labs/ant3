use std::path::{Path, PathBuf};

pub(super) fn prepare(data_dir: &Path) -> crate::ServerResult<PathBuf> {
    #[cfg(target_os = "macos")]
    if let Some(home) = std::env::home_dir() {
        return prepare_macos(data_dir, &home);
    }
    Ok(data_dir.join("workspaces"))
}

#[cfg(any(target_os = "macos", all(test, unix)))]
fn prepare_macos(data_dir: &Path, home: &Path) -> crate::ServerResult<PathBuf> {
    use anyhow::Context;
    use std::fs;
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt, symlink};

    let old = data_dir.join("workspaces");
    // Custom data directories (including test daemons) own isolated workspaces.
    if data_dir != home.join("Library/Application Support/Ant3") {
        return Ok(old);
    }

    let parent = home.join(".ant3");
    let root = parent.join("workspaces");
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&parent)?;
    if parent.is_symlink() || root.is_symlink() {
        return Err(format!("refusing redirected workspace at {}", root.display()).into());
    }
    if old.is_symlink() {
        if fs::read_link(&old)? == root && root.is_dir() {
            return Ok(root);
        }
        return Err(format!("unexpected or broken workspace link at {}", old.display()).into());
    }

    if old.try_exists()? {
        if !old.is_dir() {
            return Err(format!("expected a workspace directory at {}", old.display()).into());
        }
        // rename preserves hidden files and attachments and cannot replace a
        // non-empty directory. Never merge independent workspaces file by file.
        if root.is_dir() && fs::read_dir(&old)?.next().is_none() {
            fs::remove_dir(&old)?;
        } else {
            fs::rename(&old, &root).with_context(|| {
                format!(
                    "cannot move workspace from {} to {}",
                    old.display(),
                    root.display()
                )
            })?;
        }
    }
    // Also handles a restart between rename and creation of the compatibility link.
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&root)?;
    fs::set_permissions(&root, fs::Permissions::from_mode(0o700))?;
    symlink(&root, &old)?;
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
        let root = home.join(".ant3/workspaces");
        fs::create_dir_all(&data).unwrap();
        (home, data, root)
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

        assert_eq!(prepare_macos(&data, &home).unwrap(), root);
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
        assert_eq!(prepare_macos(&data, &home).unwrap(), root);
        assert_eq!(fs::read_to_string(old.join("draft")).unwrap(), "continued");
        fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn fresh_desktop_and_interrupted_migration_keep_custom_instances_isolated() {
        let (home, data, root) = fixture();
        let custom = home.join("custom");
        assert_eq!(
            prepare_macos(&custom, &home).unwrap(),
            custom.join("workspaces")
        );
        assert!(!home.join(".ant3").exists());
        assert_eq!(prepare_macos(&data, &home).unwrap(), root);
        assert!(root.is_dir());
        let old = data.join("workspaces");
        fs::remove_file(&old).unwrap();
        fs::write(root.join("draft"), "keep").unwrap();
        assert_eq!(prepare_macos(&data, &home).unwrap(), root);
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
        assert!(prepare_macos(&data, &home).is_err());
        assert_eq!(fs::read_to_string(old.join("draft")).unwrap(), "one");
        assert_eq!(fs::read_to_string(root.join("draft")).unwrap(), "two");
        fs::rename(&old, data.join("original")).unwrap();
        symlink(&data, &old).unwrap();
        assert!(prepare_macos(&data, &home).is_err());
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
        assert_eq!(prepare_macos(&data, &home).unwrap(), root);
        assert_eq!(fs::read_to_string(old.join("draft")).unwrap(), "keep");
        fs::remove_dir_all(home).unwrap();
    }
}
