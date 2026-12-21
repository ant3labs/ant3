use anyhow::{Context as _, Result};
use rusqlite::Connection;
use std::{
    fs::{self, File, OpenOptions},
    path::{Path, PathBuf},
    time::Duration,
};

pub fn path(data_dir: &Path) -> PathBuf {
    data_dir.join("ant3.db")
}

pub fn open(data_dir: &Path) -> Result<Connection> {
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

pub fn connect(file: &Path) -> Result<Connection> {
    let db = Connection::open(file)?;
    db.busy_timeout(Duration::from_secs(5))?;
    Ok(db)
}
