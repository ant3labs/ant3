//! Directory registration and scanning on the device that owns the files.
use ant3::CancellationToken;
use ant3_platform::{
    colony_environment::{Entry, Folder, Scan, skip_directory, timestamp},
    domain::{Fault, PResult, fault},
    limits::{COLONY_DIRECTORY_ROOTS as MAX_ROOTS, COLONY_INDEX_ENTRIES as MAX_ENTRIES},
    store::Store,
};
use std::{
    fs,
    path::{Path, PathBuf},
    time::Duration,
};
use walkdir::WalkDir;

pub fn add_colony_folders(store: &Store, paths: Vec<PathBuf>) -> PResult<Vec<Folder>> {
    if paths.is_empty() || paths.len() > MAX_ROOTS {
        return Err(fault(400, "invalid_colony_folder_count"));
    }
    let paths = paths
        .into_iter()
        .map(|path| {
            if !path.is_absolute() {
                return Err(fault(400, "invalid_colony_folder"));
            }
            let path = path
                .canonicalize()
                .map_err(|_| fault(400, "colony_folder_unavailable"))?;
            if !path.is_dir() {
                return Err(fault(400, "invalid_colony_folder"));
            }
            path.into_os_string()
                .into_string()
                .map_err(|_| fault(400, "invalid_colony_folder"))
        })
        .collect::<PResult<Vec<_>>>()?;
    store.register_colony_folders(paths)
}

fn scan(root: &Path, shutdown: &CancellationToken) -> Result<Scan, &'static str> {
    if !root
        .canonicalize()
        .is_ok_and(|path| path == root && path.is_dir())
    {
        return Err("colony_folder_unavailable");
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
        if shutdown.is_cancelled() {
            return Err("colony_scan_interrupted");
        }
        let Ok(item) = item else {
            scan.incomplete = true;
            continue;
        };
        let kind = if item.file_type().is_dir() {
            "directory"
        } else if item.file_type().is_file() {
            "file"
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

pub async fn index_colony_folders(store: Store, shutdown: CancellationToken) {
    while !shutdown.is_cancelled() {
        let indexed = {
            let store = store.clone();
            let shutdown = shutdown.clone();
            tokio::task::spawn_blocking(move || {
                let Some(job) = store.take_colony_scan()? else {
                    return Ok(false);
                };
                let result = scan(Path::new(&job.root), &shutdown);
                if !shutdown.is_cancelled() {
                    store.finish_colony_scan(job, result)?;
                }
                Ok::<_, Fault>(true)
            })
            .await
        };
        match indexed {
            Ok(Ok(true)) => continue,
            Ok(Ok(false)) => {}
            Ok(Err(error)) => eprintln!("colony index: {error}"),
            Err(error) => eprintln!("colony index worker: {error}"),
        }
        tokio::select! {
            _ = shutdown.cancelled() => break,
            _ = tokio::time::sleep(Duration::from_millis(400)) => {}
        }
    }
}

#[test]
fn indexed_counts_respect_folder_type_and_time() {
    use ant3_platform::colony_environment::Search;
    let store = Store::memory().unwrap();
    let root = std::env::temp_dir().canonicalize().unwrap();
    let folder = add_colony_folders(&store, vec![root]).unwrap().remove(0);
    let job = store.take_colony_scan().unwrap().unwrap();
    let entries = ["a.MP3", "b.wav", "c.mp3", "d.txt"].into_iter().enumerate()
        .map(|(index,path)| Entry { path:path.into(),kind:"file",modified_at:Some(index as i64) }).collect();
    store.finish_colony_scan(job, Ok(Scan {entries,incomplete:true})).unwrap();
    let mut query = Search {folder_id:Some(folder.id), extensions: vec!["mp3".into(), ".WAV".into()],
        modified_before:Some(2),count_only:true,..Default::default()};
    let result = store.colony_environment_search(&query).unwrap();
    assert_eq!(result["indexed_matches"],2);
    assert_eq!(result["incomplete_folders"],1);
    query.count_only = false;
    query.modified_since=Some(1);
    assert_eq!(store.colony_environment_search(&query).unwrap()["entries"][0]["path"],"b.wav");
}
