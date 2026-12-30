use anyhow::{Context as _, Result};
use std::{
    fs::{self, File, OpenOptions},
    path::{Path, PathBuf},
};

pub fn path(data_dir: &Path) -> PathBuf {
    data_dir.join("ant3.db")
}

/// The caller holds the exclusive daemon.lock for this data directory.
pub fn prepare_for_daemon(data_dir: &Path) -> Result<PathBuf> {
    let file = path(data_dir);
    if file.try_exists()? {
        retire_obsolete_lock(data_dir);
        return Ok(file);
    }
    fs::create_dir_all(data_dir)?;
    if file.try_exists()? {
        retire_obsolete_lock(data_dir);
        return Ok(file);
    }
    private_file(&file).context("unable to create ant3.db")?;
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
