use crate::database;
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension as _, Transaction, TransactionBehavior, params};
use std::{
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
};

const MIGRATED: &str = "embedded_runtime_migrated";

pub(super) fn migrate_imported_sessions(tx: &Transaction<'_>) -> Result<()> {
    let exists = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM main.sqlite_schema WHERE type='table' AND name='imported_sessions')",
        [],
        |row| row.get::<_, bool>(0),
    )?;
    if exists {
        // An empty provider ID denotes imports shared by all instances of the source.
        tx.execute_batch(
            "INSERT INTO agent_imported_sessions
                 (provider_id, source, session_id, project, modified_at, title, messages)
             SELECT '', source, session_id, project, modified_at, title, messages
             FROM main.imported_sessions WHERE true
             ON CONFLICT(provider_id, source, session_id) DO NOTHING;
             DROP TABLE main.imported_sessions;",
        )?;
    }
    Ok(())
}

pub(super) fn consolidate_runtime(db: &Connection, app_dir: &Path) -> Result<PathBuf> {
    let legacy = app_dir.join("runtime");
    let legacy_database = database::path(&legacy);
    if !legacy.try_exists()? {
        return Ok(app_dir.into());
    }
    ensure!(
        fs::symlink_metadata(&legacy)?.is_dir(),
        "无效的 Ant³ 旧运行时目录"
    );

    let local_lock = database::private_file(&app_dir.join("daemon.lock"))?;
    let legacy_lock = database::private_file(&legacy.join("daemon.lock"))?;
    local_lock
        .try_lock()
        .context("停止当前 Ant³ 运行时后才能迁移内置运行时")?;
    legacy_lock
        .try_lock()
        .context("停止旧版 Ant³ 内置运行时后才能迁移")?;

    let migrated: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM desktop_preferences WHERE key=?1)",
        [MIGRATED],
        |row| row.get(0),
    )?;
    let platform = legacy.join("platform.sqlite");
    let sharing = legacy.join("sharing.sqlite");
    ensure!(
        !platform.is_file() || !legacy_database.is_file(),
        "旧运行时同时存在 platform.sqlite 和 ant3.db，已保留两份数据"
    );
    let old_token = legacy.join("token");
    let new_token = app_dir.join("token");
    if old_token.is_file() && new_token.is_file() {
        ensure!(
            fs::read(&old_token)? == fs::read(&new_token)?,
            "两份 Ant³ 运行时的访问令牌不同，已保留原有数据"
        );
    }
    if !migrated && (legacy_database.is_file() || platform.is_file() || sharing.is_file()) {
        if sharing.try_exists()? {
            // Prepare under the legacy daemon lock before opening the shared tables.
            database::prepare_legacy_runtime(&legacy)?;
            database::migrate_legacy_sharing(&legacy, &sharing)?;
        }
        let file = database::prepare_legacy_runtime(&legacy)?;
        copy_runtime_database(db, &file)?;
    }
    if sharing.is_file() {
        // A prior migration may have copied the runtime but left the sharing database.
        database::migrate_legacy_sharing(app_dir, &sharing)?;
    }
    let old_source = format!("local:{}", legacy.display());
    let new_source = format!("local:{}", app_dir.display());
    let tx = Transaction::new_unchecked(db, TransactionBehavior::Immediate)?;
    tx.execute(
        "UPDATE connection_config SET data_dir=?1 WHERE data_dir=?2",
        params![app_dir.to_str(), legacy.to_str()],
    )?;
    tx.execute(
        "UPDATE workshop_outbox SET source=?1 WHERE source=?2",
        params![new_source, old_source],
    )?;
    tx.execute(
        "UPDATE OR IGNORE workshop_history SET source=?1 WHERE source=?2",
        params![new_source, old_source],
    )?;
    tx.execute(
        "UPDATE OR IGNORE ant_numbers SET workspace=?1 WHERE workspace=?2",
        params![
            app_dir.as_os_str().as_encoded_bytes(),
            legacy.as_os_str().as_encoded_bytes()
        ],
    )?;
    tx.commit()?;

    database::archive_legacy_database(&legacy_database, app_dir)?;
    for entry in fs::read_dir(&legacy)? {
        let entry = entry?;
        let name = entry.file_name();
        match name.to_str() {
            Some("daemon.lock") => {}
            Some("database.lock" | "server.pid") => fs::remove_file(entry.path())?,
            Some("token") if new_token.is_file() => fs::remove_file(entry.path())?,
            _ => move_runtime_entry(&entry.path(), &app_dir.join(&name))?,
        }
    }
    fs::remove_file(legacy.join("daemon.lock"))?;
    fs::remove_dir(&legacy)?;
    Ok(app_dir.into())
}

fn move_runtime_entry(from: &Path, to: &Path) -> Result<()> {
    match fs::symlink_metadata(to) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => fs::rename(from, to)?,
        Err(error) => return Err(error.into()),
        Ok(metadata) if metadata.is_dir() && fs::symlink_metadata(from)?.is_dir() => {
            for entry in fs::read_dir(from)? {
                let entry = entry?;
                move_runtime_entry(&entry.path(), &to.join(entry.file_name()))?;
            }
            fs::remove_dir(from)?;
        }
        Ok(_) => {
            // Keep the canonical file and preserve the second copy alongside it.
            let mut archive = to
                .file_name()
                .context("旧运行时文件没有名称")?
                .to_os_string();
            archive.push(format!(".{}.bak", uuid::Uuid::new_v4()));
            fs::rename(from, to.with_file_name(archive))?;
        }
    }
    Ok(())
}

fn identifier(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

fn copy_runtime_database(db: &Connection, file: &Path) -> Result<()> {
    ensure!(db.is_autocommit(), "无法在现有事务中合并 Ant³ 数据库");
    let foreign_keys: bool = db.pragma_query_value(None, "foreign_keys", |row| row.get(0))?;
    database::attach_legacy(db, file)?;
    let result = (|| -> Result<()> {
        // The legacy tables reference one another in both directions. Check the completed
        // copy before committing, once all parent and child rows are present.
        db.pragma_update(None, "foreign_keys", false)?;
        let tx = Transaction::new_unchecked(db, TransactionBehavior::Immediate)?;
        let version: i64 = tx.query_row("PRAGMA legacy.user_version", [], |row| row.get(0))?;
        let current: i64 = tx.pragma_query_value(None, "user_version", |row| row.get(0))?;
        ensure!(
            current == 0 || version == 0 || current == version,
            "两个 Ant³ 运行时的数据库版本不同，请先升级到同一版本再合并"
        );
        let objects = {
            let mut stmt = tx.prepare(
                "SELECT type, name, sql FROM legacy.sqlite_schema
                 WHERE sql IS NOT NULL AND name NOT GLOB 'sqlite_*'
                 ORDER BY CASE type WHEN 'table' THEN 0 WHEN 'index' THEN 1 ELSE 2 END",
            )?;
            stmt.query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?
        };
        let mut tables = Vec::new();
        for (_, name, sql) in objects.iter().filter(|(kind, _, _)| kind == "table") {
            let occupied: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM main.sqlite_schema WHERE name=?1)",
                [name],
                |row| row.get(0),
            )?;
            if !occupied {
                tx.execute(sql, [])?;
            }
            tables.push((name, occupied));
        }
        for (name, occupied) in tables {
            let table = identifier(name);
            let existing_rows = if occupied {
                format!(" EXCEPT SELECT * FROM main.{table}")
            } else {
                String::new()
            };
            tx.execute(
                &format!("INSERT INTO main.{table} SELECT * FROM legacy.{table}{existing_rows}"),
                [],
            )
            .with_context(|| format!("无法合并 Ant³ 数据表 {name}，已保留原有数据"))?;
        }
        let has_sequence: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM legacy.sqlite_schema WHERE name='sqlite_sequence')",
            [],
            |row| row.get(0),
        )?;
        if has_sequence {
            tx.execute_batch(
                "UPDATE main.sqlite_sequence SET seq=max(seq,coalesce(
                    (SELECT seq FROM legacy.sqlite_sequence WHERE name=main.sqlite_sequence.name), seq));
                 INSERT INTO main.sqlite_sequence
                 SELECT * FROM legacy.sqlite_sequence WHERE name NOT IN (SELECT name FROM main.sqlite_sequence);",
            )?;
        }
        for (_, name, sql) in objects.iter().filter(|(kind, _, _)| kind != "table") {
            let exists = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM main.sqlite_schema WHERE name=?1)",
                [name],
                |row| row.get::<_, bool>(0),
            )?;
            if !exists {
                tx.execute(sql, [])?;
            }
        }
        migrate_imported_sessions(&tx)?;
        if let Some((child, parent)) = tx
            .query_row("PRAGMA main.foreign_key_check", [], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(2)?))
            })
            .optional()?
        {
            anyhow::bail!("无法合并 Ant³ 数据表 {child}，存在缺失的 {parent} 引用，已保留原有数据");
        }
        tx.pragma_update(None, "user_version", current.max(version))?;
        tx.execute(
            "INSERT OR IGNORE INTO desktop_preferences(key,value) VALUES (?1,'true')",
            [MIGRATED],
        )?;
        tx.commit()?;
        Ok(())
    })();
    let detached = db.execute("DETACH DATABASE legacy", []);
    let restored = db.pragma_update(None, "foreign_keys", foreign_keys);
    restored?;
    result?;
    detached?;
    Ok(())
}

pub(super) fn migrate_route_catalogs(db: &Connection, app_dir: &Path) -> Result<()> {
    let root = app_dir.join("environments");
    if !fs::symlink_metadata(&root).is_ok_and(|entry| entry.is_dir()) {
        return Ok(());
    }
    for entry in fs::read_dir(&root)? {
        let entry = entry?;
        let Some(id) = entry
            .file_name()
            .to_str()
            .and_then(|id| uuid::Uuid::parse_str(id).ok())
        else {
            continue;
        };
        if !entry.file_type()?.is_dir() {
            continue;
        }
        let dir = entry.path();
        let cache = dir.join("route-catalog.json");
        if fs::symlink_metadata(&cache).is_ok_and(|entry| entry.is_file()) {
            let json = fs::read_to_string(&cache)?;
            if let Some(host_id) = serde_json::from_str::<serde_json::Value>(&json)
                .ok()
                .and_then(|value| value["host_id"].as_str().map(str::to_owned))
            {
                db.execute(
                    "UPDATE linked_environments SET route_catalog=?1
                     WHERE id=?2 AND route_catalog IS NULL AND (host_id IS NULL OR host_id=?3)",
                    params![json, id.to_string(), host_id],
                )?;
            }
            fs::remove_file(cache)?;
        }
        let _ = fs::remove_dir(dir);
    }
    if let Err(error) = fs::remove_dir(&root) {
        if error.kind() != ErrorKind::DirectoryNotEmpty {
            return Err(error.into());
        }
        let backups = app_dir.join("Backups");
        let destination = if backups.is_dir() { &backups } else { app_dir };
        fs::rename(
            &root,
            destination.join(format!("environments.{}.bak", uuid::Uuid::new_v4())),
        )?;
    }
    Ok(())
}
