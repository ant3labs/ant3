use anyhow::{Context as _, Result, ensure};
use rusqlite::{Connection, OptionalExtension as _, Transaction, TransactionBehavior};
use std::{
    fs::{self, File, OpenOptions},
    path::{Path, PathBuf},
    time::Duration,
};

pub fn path(data_dir: &Path) -> PathBuf {
    data_dir.join("ant3.db")
}

pub(crate) fn open(data_dir: &Path) -> Result<Connection> {
    connect(&prepare(data_dir, false)?)
}

/// The caller holds the exclusive daemon.lock for this data directory.
pub fn prepare_for_daemon(data_dir: &Path) -> Result<PathBuf> {
    prepare(data_dir, true)
}

fn prepare(data_dir: &Path, owns_daemon_lock: bool) -> Result<PathBuf> {
    let file = path(data_dir);
    if file.try_exists()? {
        retire_obsolete_lock(data_dir);
        return Ok(file);
    }
    fs::create_dir_all(data_dir)?;
    let _daemon_lock = if owns_daemon_lock {
        None
    } else {
        let lock = private_file(&data_dir.join("daemon.lock"))?;
        lock.try_lock()
            .context("stop the old Ant³ daemon before initializing ant3.db")?;
        Some(lock)
    };
    if file.try_exists()? {
        retire_obsolete_lock(data_dir);
        return Ok(file);
    }
    private_file(&file)?;
    retire_obsolete_lock(data_dir);
    Ok(file)
}

fn retire_obsolete_lock(data_dir: &Path) {
    let file = data_dir.join("database.lock");
    if fs::symlink_metadata(&file).is_ok_and(|metadata| metadata.is_file() && metadata.len() == 0)
        && let Ok(legacy) = OpenOptions::new().read(true).write(true).open(&file)
        && legacy.try_lock().is_ok()
    {
        let _ = fs::remove_file(file);
    }
}

pub fn private_file(path: &Path) -> std::io::Result<File> {
    let mut options = OpenOptions::new();
    options.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    options.open(path)
}

pub(crate) fn connect(file: &Path) -> Result<Connection> {
    let db = Connection::open(file)?;
    db.busy_timeout(Duration::from_secs(5))?;
    db.pragma_update(None, "synchronous", "FULL")?;
    Ok(db)
}

// Explicit migration helpers used by the desktop updater.
/// The desktop updater holds the daemon lock while normalizing the old runtime.
pub(crate) fn prepare_legacy_runtime(data_dir: &Path) -> Result<PathBuf> {
    let legacy = data_dir.join("platform.sqlite");
    let file = path(data_dir);
    if legacy.try_exists()? {
        ensure!(!file.try_exists()?, "both runtime databases exist");
        let old = connect(&legacy)?;
        let journal: String = old.query_row("PRAGMA journal_mode=DELETE", [], |row| row.get(0))?;
        ensure!(journal == "delete", "could not checkpoint platform.sqlite");
        old.close().map_err(|(_, error)| error)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            fs::set_permissions(&legacy, fs::Permissions::from_mode(0o600))?;
        }
        fs::rename(legacy, &file)?;
    }
    prepare_for_daemon(data_dir)
}

pub(crate) fn migrate_legacy_sharing(data_dir: &Path, legacy: &Path) -> Result<()> {
    if !legacy.try_exists()? {
        return Ok(());
    }
    import_legacy_tables(
        &open(data_dir)?,
        legacy,
        &[
            "identity",
            "pairing_links",
            "paired_clients",
            "route_identity",
        ],
        &[],
    )?;
    crate::Database::open(&path(data_dir))?;
    archive_legacy_database(legacy, data_dir)
}

pub fn import_legacy_desktop_pairing(data_dir: &Path, legacy: &Path) -> Result<()> {
    if !legacy.try_exists()? {
        return Ok(());
    }
    let db = crate::Database::open(&path(data_dir))?;
    let connection = db.lock()?;
    attach_legacy(&connection, legacy)?;
    let result = (|| -> Result<()> {
        let tx = Transaction::new_unchecked(&connection, TransactionBehavior::Immediate)?;
        let imported: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM desktop_preferences WHERE key='legacy_pairing_imported')",
            [],
            |row| row.get(0),
        )?;
        let has_old_marker: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('identity') WHERE name='imported_desktop')",
            [], |row| row.get(0),
        )?;
        let already_imported = imported
            || (has_old_marker
                && tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM identity WHERE imported_desktop=1)",
                    [],
                    |row| row.get::<_, bool>(0),
                )?);
        if !already_imported {
            for (table, required, optional) in [
                (
                    "pairing_links",
                    "id, secret_hash, expires_at",
                    [("label", "NULL"), ("permissions", "0")],
                ),
                (
                    "paired_clients",
                    "id, name, secret_hash, expires_at",
                    [("last_seen", "NULL"), ("permissions", "0")],
                ),
            ] {
                let mut columns = tx.prepare("SELECT name FROM pragma_table_info(?1, 'legacy')")?;
                let columns = columns
                    .query_map([table], |row| row.get::<_, String>(0))?
                    .collect::<rusqlite::Result<Vec<_>>>()?;
                if columns.is_empty() {
                    continue;
                }
                let [(first, first_default), (second, second_default)] = optional;
                let value = |column, default| {
                    if columns.iter().any(|name| name == column) {
                        column
                    } else {
                        default
                    }
                };
                let first_value = value(first, first_default);
                let second_value = value(second, second_default);
                tx.execute(
                    &format!(
                        "INSERT OR IGNORE INTO main.{table} ({required}, {first}, {second})
                         SELECT {required}, {first_value}, {second_value}
                         FROM legacy.{table} WHERE expires_at > ?1"
                    ),
                    [crate::now()],
                )?;
            }
            tx.execute("INSERT INTO desktop_preferences(key,value) VALUES('legacy_pairing_imported','true')", [])?;
        }
        tx.commit()?;
        Ok(())
    })();
    let detach = connection.execute("DETACH DATABASE legacy", []);
    result?;
    detach?;
    Ok(())
}

pub(crate) fn attach_legacy(db: &Connection, file: &Path) -> Result<()> {
    let mut uri = url::Url::from_file_path(file.canonicalize()?)
        .map_err(|_| anyhow::anyhow!("invalid legacy database path"))?;
    uri.set_query(Some("mode=ro"));
    db.execute("ATTACH DATABASE ?1 AS legacy", [uri.as_str()])?;
    Ok(())
}

pub(crate) fn archive_legacy_database(file: &Path, data_dir: &Path) -> Result<()> {
    if !file.try_exists()? {
        return Ok(());
    }
    let old = Connection::open_with_flags(file, rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    old.busy_timeout(Duration::from_secs(5))?;
    let mode: String = old.query_row("PRAGMA journal_mode=DELETE", [], |row| row.get(0))?;
    ensure!(mode == "delete", "could not checkpoint {}", file.display());
    old.close().map_err(|(_, error)| error)?;
    let backups = data_dir.join("Backups");
    let destination = if backups.is_dir() { &backups } else { data_dir };
    let name = file
        .file_name()
        .context("missing legacy database filename")?;
    let archive = destination.join(format!(
        "{}.{}.bak",
        name.to_string_lossy(),
        uuid::Uuid::new_v4()
    ));
    match fs::rename(file, archive) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
    }
}

/// Copy the named tables from an older component before initializing its schema.
/// Append new records only for tables whose entries are never removed individually.
pub(crate) fn import_legacy_tables(
    db: &Connection,
    file: &Path,
    tables: &[&str],
    append: &[&str],
) -> Result<()> {
    if !file.try_exists()? {
        return Ok(());
    }
    attach_legacy(db, file)?;
    let result = (|| -> Result<()> {
        let tx = Transaction::new_unchecked(db, TransactionBehavior::Immediate)?;
        for table in tables {
            let exists: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM main.sqlite_schema WHERE type='table' AND name=?1)",
                [table],
                |row| row.get(0),
            )?;
            if exists && !append.contains(table) {
                continue;
            }
            let create: Option<String> = tx
                .query_row(
                    "SELECT sql FROM legacy.sqlite_schema WHERE type='table' AND name=?1",
                    [table],
                    |row| row.get(0),
                )
                .optional()?;
            if let Some(create) = create {
                ensure!(
                    table
                        .bytes()
                        .all(|byte| byte.is_ascii_lowercase() || byte == b'_'),
                    "invalid legacy table name"
                );
                if !exists {
                    tx.execute(&create, [])?;
                }
                tx.execute(
                    &format!(
                        "INSERT INTO main.{table} SELECT * FROM legacy.{table} WHERE true
                         ON CONFLICT DO NOTHING"
                    ),
                    [],
                )?;
            }
        }
        tx.commit()?;
        Ok(())
    })();
    let detach = db.execute("DETACH DATABASE legacy", []);
    result?;
    detach?;
    Ok(())
}
