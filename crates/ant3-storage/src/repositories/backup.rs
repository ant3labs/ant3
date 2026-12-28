//! Online consistent SQLite backup and offline restore helpers.

use crate::{Database, PResult, fault};
use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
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

fn lexical_path(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                out.pop();
            }
            _ => out.push(component.as_os_str()),
        }
    }
    out
}

fn clean_relative(path: &Path) -> Option<PathBuf> {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            std::path::Component::Normal(part) => out.push(part),
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                if !out.pop() {
                    return None;
                }
            }
            _ => return None,
        }
    }
    Some(out)
}

fn canonical_existing(path: &Path) -> std::io::Result<PathBuf> {
    if let Ok(canonical) = path.canonicalize() {
        return Ok(canonical);
    }
    let mut ancestor = path.to_path_buf();
    let mut suffix = Vec::new();
    loop {
        let Some(name) = ancestor.file_name() else {
            return path.canonicalize();
        };
        suffix.push(name.to_os_string());
        ancestor.pop();
        if let Ok(mut base) = ancestor.canonicalize() {
            for part in suffix.iter().rev() {
                base.push(part);
            }
            return Ok(lexical_path(&base));
        }
    }
}

fn copy_tree(
    root: &Path,
    source: &Path,
    destination: &Path,
    files: &mut u64,
    bytes: &mut u64,
    links: &mut Vec<Value>,
) -> std::io::Result<()> {
    fs::create_dir_all(destination)?;
    set_private(destination, 0o700);
    let canonical_root = root.canonicalize()?;
    for entry in fs::read_dir(source)? {
        let entry = entry?;
        let path = entry.path();
        let meta = fs::symlink_metadata(&path)?;
        if meta.file_type().is_symlink() {
            let link = fs::read_link(&path)?;
            // Preserve only relative links that stay inside the backed-up tree.
            // Escaping or broken links fail the backup instead of being lost silently.
            let resolved = lexical_path(&path.parent().unwrap_or(root).join(&link));
            if !link.is_relative()
                || !resolved.starts_with(canonical_root.as_path())
                || !path.canonicalize().is_ok_and(|target| target.starts_with(&canonical_root))
            {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "workspace contains an external or broken symlink",
                ));
            }
            let rel = path
                .strip_prefix(root)
                .map_err(|_| std::io::Error::other("symlink outside workspace"))?;
            links.push(json!({
                "path": rel.to_string_lossy().replace('\\', "/"),
                "target": link.to_string_lossy(),
            }));
        } else if meta.is_dir() {
            let target = destination.join(entry.file_name());
            copy_tree(root, &path, &target, files, bytes, links)?;
        } else if meta.is_file() {
            let target = destination.join(entry.file_name());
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

fn current_workspace_root(data_dir: &Path, database: &Path) -> PathBuf {
    let configured = Connection::open_with_flags(database, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .ok()
        .and_then(|connection| {
            connection
                .query_row(
                    "SELECT json_extract(value,'$') FROM settings WHERE key='workspace_root'",
                    [],
                    |row| row.get::<_, String>(0),
                )
                .optional()
                .ok()
                .flatten()
        });
    if let Some(value) = configured {
        let expanded = if let Some(rest) = value.strip_prefix('~') {
            std::env::home_dir()
                .map(|home| home.join(rest))
                .unwrap_or_else(|| PathBuf::from(&value))
        } else {
            PathBuf::from(&value)
        };
        let joined = if expanded.is_absolute() {
            expanded
        } else {
            data_dir.join(expanded)
        };
        if let Ok(canonical) = canonical_existing(&joined) {
            return canonical;
        }
    }
    if let Some(home) = std::env::home_dir()
        && data_dir == home.join("Library/Application Support/Ant3")
        && let Ok(canonical) = canonical_existing(&home.join(".ant3"))
    {
        return canonical;
    }
    canonical_existing(&data_dir.join("workspaces")).unwrap_or_else(|_| data_dir.join("workspaces"))
}

fn manifest_target(
    data_dir: &Path,
    workspace_root: &str,
    current_workspace: &Path,
) -> Result<PathBuf, ()> {
    if workspace_root.is_empty() || workspace_root.contains('\0') {
        return Err(());
    }
    let data_abs = canonical_existing(data_dir).map_err(|_| ())?;
    let path = Path::new(workspace_root);
    if !path.is_absolute()
        && path.components().any(|part| matches!(part, std::path::Component::ParentDir))
    {
        return Err(());
    }
    let target = if path.is_absolute() {
        lexical_path(path)
    } else {
        lexical_path(&data_abs.join(path))
    };
    let canonical_target = canonical_existing(&target).map_err(|_| ())?;
    let current = canonical_existing(current_workspace).unwrap_or_else(|_| current_workspace.to_path_buf());
    let inside_data = canonical_target.starts_with(&data_abs) && canonical_target != data_abs;
    let is_current_workspace = canonical_target == current && canonical_target != data_abs;
    if (!inside_data && !is_current_workspace)
        || canonical_target == Path::new("/")
        || canonical_target == std::env::home_dir().as_deref().unwrap_or(Path::new(""))
        || canonical_target.is_symlink()
    {
        return Err(());
    }
    Ok(canonical_target)
}

fn validated_links(
    links_value: &Value,
) -> Result<Vec<(PathBuf, PathBuf)>, ()> {
    let mut links = Vec::new();
    let Some(items) = links_value.as_array() else {
        return Ok(links);
    };
    for item in items {
        let rel = item["path"].as_str().ok_or(())?;
        let link = item["target"].as_str().ok_or(())?;
        if link.is_empty() || link.contains('\0') {
            return Err(());
        }
        let rel_path = clean_relative(Path::new(rel)).ok_or(())?;
        if rel_path.as_os_str().is_empty() {
            return Err(());
        }
        let link_path = Path::new(link);
        let parent = rel_path.parent().unwrap_or_else(|| Path::new(""));
        let combined = clean_relative(&parent.join(link_path)).ok_or(())?;
        links.push((rel_path, combined));
    }
    Ok(links)
}

fn restore_links(target: &Path, links: &[(PathBuf, PathBuf)]) -> std::io::Result<()> {
    if links.is_empty() {
        return Ok(());
    }
    #[cfg(unix)]
    {
        for (rel, link) in links {
            let destination = target.join(rel);
            if let Some(parent) = destination.parent() {
                fs::create_dir_all(parent)?;
            }
            std::os::unix::fs::symlink(link, destination)?;
        }
        Ok(())
    }
    #[cfg(not(unix))]
    {
        let _ = (target, links);
        Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "symlink restore unsupported on this platform",
        ))
    }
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
    if !(55..=crate::SCHEMA_VERSION).contains(&schema_version) {
        return Err(fault(422, "database_version_unsupported"));
    }
    let tables: i64 = connection.query_row(
        "SELECT count(*) FROM sqlite_schema WHERE type='table' AND name NOT LIKE 'sqlite_%'",
        [],
        |row| row.get(0),
    )?;
    for required in ["runs", "model_services", "settings", "instances"] {
        let exists: i64 = connection
            .query_row(
                "SELECT count(*) FROM sqlite_master WHERE type='table' AND name=?",
                [required],
                |row| row.get(0),
            )
            .unwrap_or_default();
        if exists != 1 {
            return Err(fault(422, "backup_integrity_failed"));
        }
    }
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

/// Snapshot workspace files beside a database backup. The caller should hold
/// the workspace write barrier so files stay aligned with the database snapshot.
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
        let mut links = Vec::new();
        let mut workspace_included = false;
        let workspace_value = match workspace_root.filter(|root| root.is_dir()) {
            Some(root) => {
                workspace_included = true;
                copy_tree(
                    root,
                    root,
                    &files_dir.join("workspace"),
                    &mut workspace_files,
                    &mut workspace_bytes,
                    &mut links,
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
        let manifest = json!({
            "format": BUNDLE_FORMAT,
            "database": database_backup.file_name().and_then(|name| name.to_str()),
            "created_at": crate::now(),
            "schema_version": crate::SCHEMA_VERSION,
            "workspace_root": workspace_value,
            "workspace_included": workspace_included,
            "workspace_files": workspace_files,
            "workspace_bytes": workspace_bytes,
            "workspace_skipped_symlinks": 0,
            "workspace_links": links,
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
            "workspace_skipped_symlinks": 0,
            "workspace_links": links,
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
            // Use a dedicated connection so a long VACUUM INTO does not hold the
            // daemon's single-connection Mutex and starve lease heartbeats/writes.
            let source_file = self.database_file()?;
            let result = Connection::open(&source_file)
                .and_then(|connection| {
                    connection.busy_timeout(std::time::Duration::from_secs(10))?;
                    connection.execute("VACUUM INTO ?1", params![destination_text])?;
                    Ok(connection)
                });
            if result.is_err() {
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
fn count_snapshot_files(root: &Path) -> Result<(u64, u64), ()> {
    let mut files = 0u64;
    let mut bytes = 0u64;
    for entry in fs::read_dir(root).map_err(|_| ())? {
        let entry = entry.map_err(|_| ())?;
        let meta = fs::symlink_metadata(entry.path()).map_err(|_| ())?;
        if meta.file_type().is_symlink() {
            return Err(());
        }
        if meta.is_dir() {
            let (sub_files, sub_bytes) = count_snapshot_files(&entry.path())?;
            files = files.checked_add(sub_files).ok_or(())?;
            bytes = bytes.checked_add(sub_bytes).ok_or(())?;
        } else if meta.is_file() {
            files = files.checked_add(1).ok_or(())?;
            bytes = bytes.checked_add(meta.len()).ok_or(())?;
        }
    }
    Ok((files, bytes))
}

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
        if manifest["format"].as_i64() != Some(BUNDLE_FORMAT)
            || manifest["schema_version"].as_i64() != validated["schema_version"].as_i64()
        {
            return Err(fault(422, "backup_manifest_invalid"));
        }
        Some(manifest)
    } else {
        None
    };

    let database = data_dir.join("ant3.db");
    let prepared_workspace = if let Some(manifest) = &manifest
        && manifest["workspace_included"] == true
    {
        let current_workspace = current_workspace_root(data_dir, &database);
        let target = manifest_target(
            data_dir,
            manifest["workspace_root"].as_str().unwrap_or_default(),
            &current_workspace,
        )
        .map_err(|()| fault(422, "backup_manifest_invalid"))?;
        let links = validated_links(&manifest["workspace_links"])
            .map_err(|()| fault(422, "backup_manifest_invalid"))?;
        if !links.is_empty() && !cfg!(unix) {
            return Err(fault(422, "backup_symlink_restore_unsupported"));
        }
        let snapshot = files_dir.join("workspace");
        if !snapshot.is_dir() {
            return Err(fault(422, "backup_manifest_invalid"));
        }
        let (actual_files, actual_bytes) =
            count_snapshot_files(&snapshot).map_err(|()| fault(422, "backup_manifest_invalid"))?;
        if manifest["workspace_files"].as_u64() != Some(actual_files)
            || manifest["workspace_bytes"].as_u64() != Some(actual_bytes)
        {
            return Err(fault(422, "backup_manifest_invalid"));
        }
        Some((target, links, snapshot))
    } else {
        None
    };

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
    if let Some((target, links, snapshot)) = prepared_workspace {
        if let Some(parent) = target.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let saved_workspace = safety_dir.join("workspace");
        if target.exists() && move_to_safety(&target, &saved_workspace).is_err() {
            rollback_database(&moved);
            return Err(fault(500, "restore_write_failed"));
        }
        if restore_tree(&target, &snapshot)
            .and_then(|_| restore_links(&target, &links))
            .is_err()
        {
            remove_path(&target);
            if saved_workspace.exists() {
                let _ = move_to_safety(&saved_workspace, &target);
            }
            rollback_database(&moved);
            return Err(fault(500, "restore_write_failed"));
        }
        let manifest = manifest.as_ref();
        workspace_restored = json!({
            "workspace_root": target,
            "files": manifest.map(|m| m["workspace_files"].clone()).unwrap_or(Value::from(0)),
            "bytes": manifest.map(|m| m["workspace_bytes"].clone()).unwrap_or(Value::from(0)),
        });
    }
    Ok(json!({
        "restored_from": source,
        "database": database,
        "safety_backup": safety_dir,
        "integrity": validated["integrity"],
        "schema_version": validated["schema_version"],
        "bytes": validated["bytes"],
        "workspace": workspace_restored,
        "workspace_warning": if manifest.is_none() {
            json!("backup_manifest_missing")
        } else {
            Value::Null
        },
    }))
}
