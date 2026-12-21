use ant3_platform::store::Store;
use std::path::{Path, PathBuf};

pub(super) fn prepare(store: &Store, data_dir: &Path) -> crate::ServerResult<PathBuf> {
    let setting = store.setting_json("workspace_root")?;
    let home = std::env::home_dir();
    if let Some(setting) = setting {
        return configured(data_dir, home.as_deref(), &setting);
    }
    #[cfg(target_os = "macos")]
    if let Some(home) = home
        && data_dir == home.join("Library/Application Support/Ant3")
    {
        let root = prepare_macos(store, data_dir, &home)?;
        store.set_setting_json("workspace_root", "~/.ant3")?;
        return Ok(root);
    }
    Ok(data_dir.join("workspaces"))
}

/// Read or update this device's workspace without starting another daemon.
pub fn workspace_setting(data: &Path, path: Option<&Path>) -> crate::ServerResult<PathBuf> {
    let db = ant3_storage::Database::open(&ant3_storage::database::path(data))?;
    let home = std::env::home_dir();
    if let Some(path) = path {
        let value = path.to_str().ok_or("invalid workspace path")?;
        let root = configured(data, home.as_deref(), value)?;
        db.set_setting_json("workspace_root", value)?;
        return Ok(root);
    }
    let setting = db.setting_json("workspace_root")?;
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

#[cfg(target_os = "macos")]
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
        let owners = store.owned_workspace_ids()?;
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
