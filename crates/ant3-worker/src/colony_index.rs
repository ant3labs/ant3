//! Directory registration and scanning on the device that owns the files.
use crate::Host;
use ant3::CancellationToken;
use ant3_plugin_api::environment::{
    DIRECTORY_ROOTS as MAX_ROOTS, Entry, EntryKind, Folder, INDEX_ENTRIES as MAX_ENTRIES, Scan,
    skip_directory, timestamp,
};
use ant3_storage::error::{Fault, PResult, fault};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use std::{
    fs, io,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    sync::Semaphore,
    time::{Instant, timeout, timeout_at},
};
use walkdir::WalkDir;

pub const DIRECTORY_HELPER_FLAG: &str = "--colony-directory-helper";
const REQUEST_TIMEOUT: Duration = Duration::from_secs(6);
const SCAN_TIMEOUT: Duration = Duration::from_secs(300);
static DIRECTORY_OPERATIONS: Semaphore = Semaphore::const_new(4);

#[derive(Serialize, Deserialize)]
enum DirectoryRequest {
    Browse {
        path: Option<PathBuf>,
        offset: usize,
    },
    Validate {
        paths: Vec<PathBuf>,
    },
    Scan {
        root: PathBuf,
    },
}

fn directory_error(error: io::Error) -> Fault {
    if error.kind() == io::ErrorKind::PermissionDenied {
        fault(403, "colony_folder_permission_denied")
    } else {
        fault(400, "colony_folder_unavailable")
    }
}

fn browse(path: Option<PathBuf>, offset: usize) -> PResult<Value> {
    const PAGE: usize = 200;
    let unavailable = || fault(400, "colony_folder_unavailable");
    let path = path.or_else(std::env::home_dir).ok_or_else(unavailable)?;
    if !path.is_absolute() {
        return Err(fault(400, "invalid_colony_folder"));
    }
    let path = path.canonicalize().map_err(directory_error)?;
    let entries = fs::read_dir(&path).map_err(directory_error)?;
    let mut names = Vec::new();
    for entry in entries {
        let entry = entry.map_err(directory_error)?;
        if let Ok(name) = entry.file_name().into_string()
            && !name.starts_with('.')
            && entry.file_type().is_ok_and(|kind| kind.is_dir())
        {
            names.push(name);
        }
    }
    names.sort_unstable();
    let end = offset.saturating_add(PAGE).min(names.len());
    Ok(json!({
        "path": path.to_str().ok_or_else(unavailable)?,
        "parent": path.parent().and_then(Path::to_str),
        "directories": &names[offset.min(end)..end],
        "next_offset": (end < names.len()).then_some(end),
    }))
}

fn validate(paths: Vec<PathBuf>) -> PResult<Vec<String>> {
    if paths.is_empty() || paths.len() > MAX_ROOTS {
        return Err(fault(400, "invalid_colony_folder_count"));
    }
    paths
        .into_iter()
        .map(|path| {
            if !path.is_absolute() {
                return Err(fault(400, "invalid_colony_folder"));
            }
            let path = path.canonicalize().map_err(directory_error)?;
            if !fs::metadata(&path).map_err(directory_error)?.is_dir() {
                return Err(fault(400, "invalid_colony_folder"));
            }
            path.into_os_string()
                .into_string()
                .map_err(|_| fault(400, "invalid_colony_folder"))
        })
        .collect()
}

fn scan(root: &Path) -> PResult<Scan> {
    if root.canonicalize().map_err(directory_error)? != root
        || !fs::metadata(root).map_err(directory_error)?.is_dir()
    {
        return Err(fault(400, "colony_folder_unavailable"));
    }
    let mut scan = Scan {
        entries: Vec::new(),
        incomplete: false,
    };
    let walk = WalkDir::new(root)
        .min_depth(1)
        .follow_root_links(false)
        .into_iter()
        .filter_entry(|entry| !entry.file_type().is_dir() || !skip_directory(entry.path()));
    for item in walk {
        let Ok(item) = item else {
            scan.incomplete = true;
            continue;
        };
        let kind = if item.file_type().is_dir() {
            EntryKind::Directory
        } else if item.file_type().is_file() {
            EntryKind::File
        } else {
            continue;
        };
        let Some(path) = item.path().strip_prefix(root).ok().and_then(Path::to_str) else {
            scan.incomplete = true;
            continue;
        };
        if scan.entries.len() == MAX_ENTRIES {
            scan.incomplete = true;
            break;
        }
        let modified_at = fs::symlink_metadata(item.path())
            .and_then(|metadata| metadata.modified())
            .ok()
            .and_then(timestamp);
        scan.entries.push(Entry {
            path: path.to_owned(),
            kind,
            modified_at,
        });
    }
    Ok(scan)
}

/// Entry point for the read-only filesystem subprocess. It never opens the database.
pub fn directory_helper() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    fn reply<T: Serialize>(
        result: PResult<T>,
    ) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let wire = result.map_err(|error| (error.0, error.1));
        serde_json::to_writer(io::stdout().lock(), &wire)?;
        Ok(())
    }
    match serde_json::from_reader(io::stdin().lock())? {
        DirectoryRequest::Browse { path, offset } => reply(browse(path, offset)),
        DirectoryRequest::Validate { paths } => reply(validate(paths)),
        DirectoryRequest::Scan { root } => reply(scan(&root)),
    }
}

async fn isolated<T: DeserializeOwned>(
    request: DirectoryRequest,
    shutdown: &CancellationToken,
    duration: Duration,
) -> PResult<T> {
    let deadline = Instant::now() + duration;
    let interrupted = || fault(503, "colony_folder_interrupted");
    let expired = || fault(504, "colony_folder_timeout");
    let unavailable = || fault(500, "colony_folder_unavailable");
    let _permit = tokio::select! {
        biased;
        _ = shutdown.cancelled() => return Err(interrupted()),
        permit = timeout_at(deadline, DIRECTORY_OPERATIONS.acquire()) => {
            permit.map_err(|_| expired())?.map_err(|_| unavailable())?
        }
    };
    let request = serde_json::to_vec(&request)?;
    let mut child =
        tokio::process::Command::new(std::env::current_exe().map_err(|_| unavailable())?)
            .arg(DIRECTORY_HELPER_FLAG)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .map_err(|_| unavailable())?;
    let mut input = child.stdin.take().ok_or_else(unavailable)?;
    let mut output = child.stdout.take().ok_or_else(unavailable)?;
    let result = tokio::select! {
        biased;
        _ = shutdown.cancelled() => Err(interrupted()),
        result = timeout_at(deadline, async {
            input.write_all(&request).await.map_err(|_| unavailable())?;
            drop(input);
            let mut bytes = Vec::new();
            output.read_to_end(&mut bytes).await.map_err(|_| unavailable())?;
            if !child.wait().await.map_err(|_| unavailable())?.success() {
                return Err(unavailable());
            }
            let reply: Result<T, (u16, String)> =
                serde_json::from_slice(&bytes).map_err(|_| unavailable())?;
            reply.map_err(|(status, code)| Fault(status, code))
        }) => result.unwrap_or_else(|_| Err(expired())),
    };
    if result.is_err() && child.try_wait().ok().flatten().is_none() {
        let _ = child.start_kill();
        let _ = timeout(Duration::from_secs(1), child.wait()).await;
    }
    result
}

pub async fn browse_colony_folders(
    path: Option<PathBuf>,
    offset: usize,
    shutdown: &CancellationToken,
) -> PResult<Value> {
    isolated(
        DirectoryRequest::Browse { path, offset },
        shutdown,
        REQUEST_TIMEOUT,
    )
    .await
}

pub async fn add_colony_folders(
    store: &Host,
    paths: Vec<PathBuf>,
    shutdown: &CancellationToken,
) -> PResult<Vec<Folder>> {
    let paths: Vec<String> = isolated(
        DirectoryRequest::Validate { paths },
        shutdown,
        REQUEST_TIMEOUT,
    )
    .await?;
    if shutdown.is_cancelled() {
        return Err(fault(503, "colony_folder_interrupted"));
    }
    store.register_colony_folders(paths)
}

pub async fn index_colony_folders(store: Host, shutdown: CancellationToken) {
    while !shutdown.is_cancelled() {
        let reader = store.clone();
        match tokio::task::spawn_blocking(move || reader.take_colony_scan()).await {
            Ok(Ok(Some(job))) => {
                let result = isolated::<Scan>(
                    DirectoryRequest::Scan {
                        root: PathBuf::from(&job.root),
                    },
                    &shutdown,
                    SCAN_TIMEOUT,
                )
                .await;
                if shutdown.is_cancelled() {
                    // Startup recovery will requeue this generation.
                    break;
                }
                let result = result.map_err(|error| match error.1.as_str() {
                    "colony_folder_timeout" => "colony_scan_timeout",
                    "colony_folder_permission_denied" => "colony_folder_permission_denied",
                    _ => "colony_folder_unavailable",
                });
                let writer = store.clone();
                match tokio::task::spawn_blocking(move || writer.finish_colony_scan(job, result))
                    .await
                {
                    Ok(Ok(())) => {}
                    Ok(Err(error)) => eprintln!("colony index: {error}"),
                    Err(error) => eprintln!("colony index writer: {error}"),
                }
                continue;
            }
            Ok(Ok(None)) => {}
            Ok(Err(error)) => eprintln!("colony index: {error}"),
            Err(error) => eprintln!("colony index reader: {error}"),
        }
        tokio::select! {
            _ = shutdown.cancelled() => break,
            _ = tokio::time::sleep(Duration::from_millis(400)) => {}
        }
    }
}
