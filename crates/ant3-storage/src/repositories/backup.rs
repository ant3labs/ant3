//! Online consistent SQLite backup and offline restore helpers.

use crate::{Database, PResult, fault};
use rusqlite::{Connection, OpenFlags, params};
use serde_json::{Value, json};
use std::path::Path;

const INTEGRITY_OK: &str = "ok";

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
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let _ = std::fs::set_permissions(&backups, std::fs::Permissions::from_mode(0o700));
    }
    let safety_name = format!(
        "pre-restore-{}-{}",
        crate::now(),
        &uuid::Uuid::new_v4().simple().to_string()[..8]
    );
    let safety_dir = backups.join(&safety_name);
    std::fs::create_dir_all(&safety_dir).map_err(|_| fault(500, "restore_write_failed"))?;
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
    let temporary = data_dir.join(format!(
        ".ant3-restore-{}.db",
        uuid::Uuid::new_v4().simple()
    ));
    let copy_result = std::fs::copy(source, &temporary)
        .and_then(|_| {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt as _;
                std::fs::set_permissions(&temporary, std::fs::Permissions::from_mode(0o600))?;
            }
            Ok(())
        })
        .and_then(|_| std::fs::rename(&temporary, &database));
    if copy_result.is_err() {
        let _ = std::fs::remove_file(&temporary);
        for (original, saved) in moved.into_iter().rev() {
            let _ = std::fs::rename(saved, original);
        }
        return Err(fault(500, "restore_write_failed"));
    }
    Ok(json!({
        "restored_from": source,
        "database": database,
        "safety_backup": safety_dir,
        "integrity": validated["integrity"],
        "schema_version": validated["schema_version"],
        "bytes": validated["bytes"],
    }))
}
