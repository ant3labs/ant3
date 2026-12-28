//! Online consistent SQLite backup and offline restore helpers.

use crate::{Database, PResult, fault};
use rusqlite::{Connection, OpenFlags, params};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::fs;

const INTEGRITY_OK: &str = "ok";
const BUNDLE_FORMAT: i64 = 1;

pub fn backup_files_dir(database_backup: &Path) -> PathBuf {
    let parent = database_backup.parent().unwrap_or_else(|| Path::new("."));
    let stem = database_backup
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("backup");
    parent.join(format!("{stem}-files"))
}

fn set_private(path: &Path, mode: u32) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(mode));
    }
    #[cfg(not(unix))]
    let _ = (path, mode);
}

fn copy_tree(
    source: &Path,
    destination: &Path,
    files: &mut u64,
    bytes: &mut u64,
    skipped_symlinks: &mut u64,
) -> std::io::Result<()> {
    fs::create_dir_all(destination)?;
    set_private(destination, 0o700);
    for entry in fs::read_dir(source)? {
        let entry = entry?;
        let path = entry.path();
        let meta = fs::symlink_metadata(&path)?;
        if meta.file_type().is_symlink() {
            *skipped_symlinks += 1;
            continue;
        }
        let target = destination.join(entry.file_name());
        if meta.is_dir() {
            copy_tree(&path, &target, files, bytes, skipped_symlinks)?;
        } else if meta.is_file() {
            fs::copy(&path, &target)?;
            set_private(&target, 0o600);
            *files += 1;
            *bytes = bytes.saturating_add(meta.len());
        }
    }
    Ok(())
}

fn copy_tree_strict(source: &Path, destination: &Path) -> std::io::Result<()> {
    fs::create_dir_all(destination)?;
    set_private(destination, 0o700);
    for entry in fs::read_dir(source)? {
        let entry = entry?;
        let path = entry.path();
        let meta = fs::symlink_metadata(&path)?;
        if meta.file_type().is_symlink() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "symlink in backup",
            ));
        }
        let target = destination.join(entry.file_name());
        if meta.is_dir() {
            copy_tree_strict(&path, &target)?;
        } else if meta.is_file() {
            fs::copy(&path, &target)?;
            set_private(&target, 0o600);
        }
    }
    Ok(())
}

fn remove_path(path: &Path) {
    let _ = if path.is_dir() {
        fs::remove_dir_all(path)
    } else {
        fs::remove_file(path)
    };
}

fn move_to_safety(source: &Path, safety: &Path) -> std::io::Result<()> {
    if source.is_dir() {
        if fs::rename(source, safety).is_ok() {
            return Ok(());
        }
        copy_tree_strict(source, safety)?;
        fs::remove_dir_all(source)
    } else if source.is_file() {
        if fs::rename(source, safety).is_ok() {
            return Ok(());
        }
        fs::copy(source, safety)?;
        set_private(safety, 0o600);
        fs::remove_file(source)
    } else {
        Ok(())
    }
}

fn restore_tree(target: &Path, snapshot: &Path) -> std::io::Result<()> {
    if target.is_symlink() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "workspace symlink",
        ));
    }
    fs::create_dir_all(target)?;
    set_private(target, 0o700);
    for entry in fs::read_dir(snapshot)? {
        let entry = entry?;
        let path = entry.path();
        let meta = fs::symlink_metadata(&path)?;
        if meta.file_type().is_symlink() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "symlink in backup",
            ));
        }
        let destination = target.join(entry.file_name());
        if meta.is_dir() {
            restore_tree(&destination, &path)?;
        } else if meta.is_file() {
            fs::copy(&path, &destination)?;
            set_private(&destination, 0o600);
        }
    }
    Ok(())
}

fn manifest_target(data_dir: &Path, workspace_root: &str) -> Result<PathBuf, ()> {
    if workspace_root.is_empty() {
        return Err(());
    }
    let path = Path::new(workspace_root);
    let target = if path.is_absolute() {
        path.to_path_buf()
    } else {
        data_dir.join(path)
    };
    if target == data_dir
        || target == Path::new("/")
        || target.is_symlink()
        || (target.exists() && !target.is_dir())
    {
        return Err(());
    }
    Ok(target)
}

pub fn validate_backup(file: &Path) -> PResult<Value> {
    if !file.is_file() {
        return Err(fault(404, "backup_not_found"));
    }
    let connection = Connection::open_with_flags(file, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let integrity: String = connection.query_row("PRAGMA integrity_check", [], |row| row.get(0))?;
    if integrity != INTEGRITY_OK {
        return Err(fault(422, "backup_integrity_failed"));
    }
    let schema_version: i64 = connection.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    if schema_version <= 0 || schema_version > crate::SCHEMA_VERSION {
        return Err(fault(422, "database_version_unsupported"));
    }
    let tables: i64 = connection.query_row(
        "SELECT count(*) FROM sqlite_schema WHERE type='table' AND name NOT LIKE 'sqlite_%'",
        [],
        |row| row.get(0),
    )?;
    if tables == 0 {
        return Err(fault(422, "backup_integrity_failed"));
    }
    let bytes = std::fs::metadata(file)
        .map(|meta| meta.len())
        .unwrap_or_default();
    Ok(json!({
        "path": file,
        "bytes": bytes,
        "integrity": INTEGRITY_OK,
        "schema_version": schema_version,
        "tables": tables,
    }))
}

/// Snapshot workspace files and legacy sharing data beside a database backup.
/// The caller should hold the workspace write barrier so files stay aligned
/// with the database snapshot.
pub fn write_workspace_snapshot(
    database_backup: &Path,
    data_dir: &Path,
    workspace_root: Option<&Path>,
) -> PResult<Value> {
    let files_dir = backup_files_dir(database_backup);
    if files_dir.exists() {
        return Err(fault(409, "backup_destination_exists"));
    }
    let result = (|| -> PResult<Value> {
        fs::create_dir_all(&files_dir).map_err(|_| fault(500, "backup_write_failed"))?;
        set_private(&files_dir, 0o700);
        let mut workspace_files = 0u64;
        let mut workspace_bytes = 0u64;
        let mut skipped_symlinks = 0u64;
        let mut workspace_included = false;
        let workspace_value = match workspace_root.filter(|root| root.is_dir()) {
            Some(root) => {
                workspace_included = true;
                copy_tree(
                    root,
                    &files_dir.join("workspace"),
                    &mut workspace_files,
                    &mut workspace_bytes,
                    &mut skipped_symlinks,
                )
                .map_err(|_| fault(500, "backup_write_failed"))?;
                if root.starts_with(data_dir) {
                    root.strip_prefix(data_dir)
                        .map(|relative| relative.to_string_lossy().into_owned())
                        .unwrap_or_else(|_| root.to_string_lossy().into_owned())
                } else {
                    root.to_string_lossy().into_owned()
                }
            }
            None => String::new(),
        };
        let sharing_source = data_dir.join("sharing.sqlite");
        let sharing_included = sharing_source.is_file();
        if sharing_included {
            fs::copy(&sharing_source, files_dir.join("sharing.sqlite"))
                .map_err(|_| fault(500, "backup_write_failed"))?;
            set_private(&files_dir.join("sharing.sqlite"), 0o600);
        }
        let manifest = json!({
            "format": BUNDLE_FORMAT,
            "database": database_backup.file_name().and_then(|name| name.to_str()),
            "created_at": crate::now(),
            "schema_version": crate::SCHEMA_VERSION,
            "workspace_root": workspace_value,
            "workspace_included": workspace_included,
            "workspace_files": workspace_files,
            "workspace_bytes": workspace_bytes,
            "workspace_skipped_symlinks": skipped_symlinks,
            "sharing_included": sharing_included,
        });
        fs::write(
            files_dir.join("manifest.json"),
            serde_json::to_vec_pretty(&manifest)?,
        )
        .map_err(|_| fault(500, "backup_write_failed"))?;
        set_private(&files_dir.join("manifest.json"), 0o600);
        Ok(json!({
            "dir": files_dir,
            "manifest": manifest,
            "workspace_included": workspace_included,
            "workspace_files": workspace_files,
            "workspace_bytes": workspace_bytes,
            "workspace_skipped_symlinks": skipped_symlinks,
            "sharing_included": sharing_included,
        }))
    })();
    if result.is_err() {
        remove_path(&files_dir);
    }
    result
}

impl Database {
    pub fn backup_to(&self, destination: &Path) -> PResult<Value> {
        if destination.exists() {
            return Err(fault(409, "backup_destination_exists"));
        }
        if let Some(parent) = destination.parent() {
            std::fs::create_dir_all(parent).map_err(|_| fault(500, "backup_write_failed"))?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt as _;
                let _ = std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700));
            }
        }
        let destination_text = destination
            .to_str()
            .ok_or_else(|| fault(400, "backup_path_invalid"))?;
        {
            let connection = self.lock()?;
            if connection
                .execute("VACUUM INTO ?1", params![destination_text])
                .is_err()
            {
                let _ = std::fs::remove_file(destination);
                return Err(fault(500, "backup_write_failed"));
            }
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let _ = std::fs::set_permissions(destination, std::fs::Permissions::from_mode(0o600));
        }
        match validate_backup(destination) {
            Ok(value) => Ok(value),
            Err(error) => {
                let _ = std::fs::remove_file(destination);
                Err(error)
            }
        }
    }
}

/// Restore a validated backup while the daemon is stopped. The current database
/// files are preserved together in a pre-restore directory for manual rollback.
pub fn restore_backup(data_dir: &Path, source: &Path) -> PResult<Value> {
    let validated = validate_backup(source)?;
    std::fs::create_dir_all(data_dir).map_err(|_| fault(500, "restore_write_failed"))?;
    let lock = crate::database::private_file(&data_dir.join("daemon.lock"))
        .map_err(|_| fault(500, "restore_lock_unavailable"))?;
    if lock.try_lock().is_err() {
        return Err(fault(409, "daemon_running"));
    }
    let backups = data_dir.join("Backups");
    std::fs::create_dir_all(&backups).map_err(|_| fault(500, "restore_write_failed"))?;
    set_private(&backups, 0o700);
    let safety_name = format!(
        "pre-restore-{}-{}",
        crate::now(),
        &uuid::Uuid::new_v4().simple().to_string()[..8]
    );
    let safety_dir = backups.join(&safety_name);
    std::fs::create_dir_all(&safety_dir).map_err(|_| fault(500, "restore_write_failed"))?;
    set_private(&safety_dir, 0o700);

    let files_dir = backup_files_dir(source);
    let manifest = if files_dir.exists() {
        let bytes = fs::read(files_dir.join("manifest.json"))
            .map_err(|_| fault(422, "backup_manifest_invalid"))?;
        let manifest: Value =
            serde_json::from_slice(&bytes).map_err(|_| fault(422, "backup_manifest_invalid"))?;
        if manifest["format"].as_i64() != Some(BUNDLE_FORMAT) {
            return Err(fault(422, "backup_manifest_invalid"));
        }
        Some(manifest)
    } else {
        None
    };

    let database = data_dir.join("ant3.db");
    let mut moved = Vec::new();
    for file in [
        database.clone(),
        data_dir.join("ant3.db-wal"),
        data_dir.join("ant3.db-shm"),
    ] {
        if file.exists() {
            let name = file
                .file_name()
                .ok_or_else(|| fault(500, "restore_write_failed"))?;
            let target = safety_dir.join(name);
            std::fs::rename(&file, &target).map_err(|_| fault(500, "restore_write_failed"))?;
            moved.push((file, target));
        }
    }
    let rollback_database = |moved: &[(PathBuf, PathBuf)]| {
        let _ = fs::remove_file(&database);
        let _ = fs::remove_file(data_dir.join("ant3.db-wal"));
        let _ = fs::remove_file(data_dir.join("ant3.db-shm"));
        for (original, saved) in moved.iter().rev() {
            let _ = fs::rename(saved, original);
        }
    };
    let temporary = data_dir.join(format!(
        ".ant3-restore-{}.db",
        uuid::Uuid::new_v4().simple()
    ));
    let copy_result = fs::copy(source, &temporary)
        .map(|_| {
            set_private(&temporary, 0o600);
        })
        .and_then(|_| fs::rename(&temporary, &database));
    if copy_result.is_err() {
        let _ = fs::remove_file(&temporary);
        rollback_database(&moved);
        return Err(fault(500, "restore_write_failed"));
    }

    let mut workspace_restored = Value::Null;
    let mut sharing_restored = false;
    if let Some(manifest) = &manifest {
        if manifest["workspace_included"] == true {
            let target = match manifest_target(
                data_dir,
                manifest["workspace_root"].as_str().unwrap_or_default(),
            ) {
                Ok(target) => target,
                Err(()) => {
                    rollback_database(&moved);
                    return Err(fault(422, "backup_manifest_invalid"));
                }
            };
            if let Some(parent) = target.parent() {
                let _ = fs::create_dir_all(parent);
            }
            let saved_workspace = safety_dir.join("workspace");
            if target.exists() && move_to_safety(&target, &saved_workspace).is_err() {
                rollback_database(&moved);
                return Err(fault(500, "restore_write_failed"));
            }
            let snapshot = files_dir.join("workspace");
            if restore_tree(&target, &snapshot).is_err() {
                remove_path(&target);
                if saved_workspace.exists() {
                    let _ = move_to_safety(&saved_workspace, &target);
                }
                rollback_database(&moved);
                return Err(fault(500, "restore_write_failed"));
            }
            workspace_restored = json!({
                "workspace_root": target,
                "files": manifest["workspace_files"],
                "bytes": manifest["workspace_bytes"],
            });
        }
        if manifest["sharing_included"] == true {
            let source_sharing = files_dir.join("sharing.sqlite");
            let target_sharing = data_dir.join("sharing.sqlite");
            let saved_sharing = safety_dir.join("sharing.sqlite");
            if source_sharing.is_file() {
                if target_sharing.exists()
                    && move_to_safety(&target_sharing, &saved_sharing).is_err()
                {
                    rollback_database(&moved);
                    return Err(fault(500, "restore_write_failed"));
                }
                if fs::copy(&source_sharing, &target_sharing).is_err() {
                    let _ = fs::remove_file(&target_sharing);
                    if saved_sharing.exists() {
                        let _ = fs::rename(&saved_sharing, &target_sharing);
                    }
                    rollback_database(&moved);
                    return Err(fault(500, "restore_write_failed"));
                }
                set_private(&target_sharing, 0o600);
                sharing_restored = true;
            }
        }
    }
    Ok(json!({
        "restored_from": source,
        "database": database,
        "safety_backup": safety_dir,
        "integrity": validated["integrity"],
        "schema_version": validated["schema_version"],
        "bytes": validated["bytes"],
        "workspace": workspace_restored,
        "sharing_restored": sharing_restored,
    }))
}
