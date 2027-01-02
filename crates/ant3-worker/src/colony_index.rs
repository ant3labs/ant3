//! Directory registration and incremental content scanning on the device that owns the files.
use crate::Host;
use ant3::CancellationToken;
use ant3_plugin_api::environment::{
    DIRECTORY_ROOTS as MAX_ROOTS, Entry, EntryKind, FileChunk, Folder,
    INDEX_ENTRIES as MAX_ENTRIES, KnownFiles, MAX_INDEXED_CHUNKS_PER_FOLDER,
    MAX_INDEXED_FILE_BYTES, Scan, skip_directory, timestamp, timestamp_nanos,
};
use ant3_storage::error::{Fault, PResult, fault};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use std::{
    fs, io,
    path::{Path, PathBuf},
    process::Stdio,
    time::{Duration, SystemTime},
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
const MAX_DOCUMENT_CONTAINER_BYTES: u64 = 2 * 1024 * 1024;
const TARGET_CHUNK_CHARS: usize = 900;
const MAX_CHUNKS_PER_FILE: usize = 256;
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
        known_files: KnownFiles,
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

#[derive(Clone, Copy, PartialEq, Eq)]
enum IndexableKind {
    PlainText,
    Document,
    None,
}

fn classify_file(path: &Path, size: u64) -> IndexableKind {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase());
    match ext.as_deref() {
        Some("pdf" | "docx") => {
            if size > 0 && size <= MAX_DOCUMENT_CONTAINER_BYTES {
                IndexableKind::Document
            } else {
                IndexableKind::None
            }
        }
        Some(
            "md" | "markdown" | "txt" | "rst" | "json" | "yaml" | "yml" | "toml" | "csv" | "tsv"
            | "ini" | "conf" | "cfg" | "xml" | "html" | "htm" | "css" | "scss" | "rs" | "swift"
            | "ts" | "tsx" | "js" | "jsx" | "mjs" | "cjs" | "py" | "go" | "java" | "kt" | "kts"
            | "c" | "cc" | "cpp" | "h" | "hpp" | "cs" | "rb" | "php" | "sh" | "bash" | "zsh"
            | "sql" | "graphql" | "proto" | "dockerfile" | "makefile" | "gradle" | "plist",
        ) => {
            if size > 0 && size <= MAX_INDEXED_FILE_BYTES {
                IndexableKind::PlainText
            } else {
                IndexableKind::None
            }
        }
        None => {
            let name = path
                .file_name()
                .and_then(|n| n.to_str())
                .map(|n| n.to_ascii_lowercase())
                .unwrap_or_default();
            if matches!(name.as_str(), "readme" | "license" | "makefile" | "dockerfile")
                && size > 0
                && size <= MAX_INDEXED_FILE_BYTES
            {
                IndexableKind::PlainText
            } else {
                IndexableKind::None
            }
        }
        _ => IndexableKind::None,
    }
}

fn extract_text_from_bytes(full_path: &Path, bytes: &[u8], kind: IndexableKind) -> Option<String> {
    match kind {
        IndexableKind::PlainText => {
            if bytes.len() as u64 > MAX_INDEXED_FILE_BYTES || bytes.contains(&0) {
                return None;
            }
            let text = std::str::from_utf8(bytes).ok()?;
            (!text.trim().is_empty()).then(|| text.to_owned())
        }
        IndexableKind::Document => {
            if bytes.len() as u64 > MAX_DOCUMENT_CONTAINER_BYTES {
                return None;
            }
            let cancel = CancellationToken::new();
            let extracted = ant3_documents::extract::extract(full_path, bytes, &cancel).ok()?;
            if extracted.text.trim().is_empty() {
                return None;
            }
            let bounded: String = if extracted.text.len() > MAX_INDEXED_FILE_BYTES as usize {
                extracted
                    .text
                    .chars()
                    .take(MAX_INDEXED_FILE_BYTES as usize / 2)
                    .collect()
            } else {
                extracted.text
            };
            Some(bounded)
        }
        IndexableKind::None => None,
    }
}

/// Split text into ~900-char chunks preserving line numbers AND splitting arbitrarily
/// long single lines into consecutive chunks so tail keywords are never dropped.
fn chunk_text(rel_path: &str, text: &str) -> Vec<FileChunk> {
    let mut chunks = Vec::new();
    let mut buf = String::new();
    let mut chunk_start_line = 1usize;
    let mut current_line = 0usize;
    let mut buf_chars = 0usize;

    let flush_buf = |chunks: &mut Vec<FileChunk>,
                     buf: &mut String,
                     buf_chars: &mut usize,
                     start_line: usize,
                     end_line: usize| {
        let trimmed = buf.trim();
        if !trimmed.is_empty() && chunks.len() < MAX_CHUNKS_PER_FILE {
            chunks.push(FileChunk {
                path: rel_path.to_owned(),
                chunk_index: chunks.len(),
                line_start: start_line,
                line_end: end_line.max(start_line),
                text: trimmed.to_owned(),
            });
        }
        buf.clear();
        *buf_chars = 0;
    };

    for line in text.lines() {
        current_line += 1;
        let line_chars = line.chars().count();

        if line_chars > TARGET_CHUNK_CHARS {
            // Flush any pending multi-line buffer, then slice this long line into
            // consecutive TARGET_CHUNK_CHARS chunks without truncating its tail.
            if !buf.is_empty() {
                flush_buf(
                    &mut chunks,
                    &mut buf,
                    &mut buf_chars,
                    chunk_start_line,
                    current_line.saturating_sub(1),
                );
            }
            if chunks.len() >= MAX_CHUNKS_PER_FILE {
                return chunks;
            }
            let mut slice = String::new();
            let mut slice_chars = 0usize;
            for ch in line.chars() {
                slice.push(ch);
                slice_chars += 1;
                if slice_chars >= TARGET_CHUNK_CHARS {
                    let trimmed = slice.trim();
                    if !trimmed.is_empty() {
                        chunks.push(FileChunk {
                            path: rel_path.to_owned(),
                            chunk_index: chunks.len(),
                            line_start: current_line,
                            line_end: current_line,
                            text: trimmed.to_owned(),
                        });
                        if chunks.len() >= MAX_CHUNKS_PER_FILE {
                            return chunks;
                        }
                    }
                    slice.clear();
                    slice_chars = 0;
                }
            }
            let trimmed = slice.trim();
            if !trimmed.is_empty() && chunks.len() < MAX_CHUNKS_PER_FILE {
                chunks.push(FileChunk {
                    path: rel_path.to_owned(),
                    chunk_index: chunks.len(),
                    line_start: current_line,
                    line_end: current_line,
                    text: trimmed.to_owned(),
                });
            }
            chunk_start_line = current_line + 1;
            continue;
        }

        if !buf.is_empty() && buf_chars + line_chars + 1 > TARGET_CHUNK_CHARS {
            flush_buf(
                &mut chunks,
                &mut buf,
                &mut buf_chars,
                chunk_start_line,
                current_line.saturating_sub(1),
            );
            if chunks.len() >= MAX_CHUNKS_PER_FILE {
                return chunks;
            }
            chunk_start_line = current_line;
        }
        if !buf.is_empty() {
            buf.push('\n');
            buf_chars += 1;
        } else {
            chunk_start_line = current_line;
        }
        buf.push_str(line);
        buf_chars += line_chars;
    }

    flush_buf(
        &mut chunks,
        &mut buf,
        &mut buf_chars,
        chunk_start_line,
        current_line,
    );
    chunks
}

fn scan(root: &Path, known_files: &KnownFiles) -> PResult<Scan> {
    if root.canonicalize().map_err(directory_error)? != root
        || !fs::metadata(root).map_err(directory_error)?.is_dir()
    {
        return Err(fault(400, "colony_folder_unavailable"));
    }
    let scan_start_secs = timestamp(SystemTime::now());
    let mut scan = Scan::default();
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
        let Some(rel_path) = item.path().strip_prefix(root).ok().and_then(Path::to_str) else {
            scan.incomplete = true;
            continue;
        };
        if scan.entries.len() == MAX_ENTRIES {
            scan.incomplete = true;
            break;
        }
        let metadata = fs::symlink_metadata(item.path()).ok();
        let modified_time = metadata.as_ref().and_then(|m| m.modified().ok());
        let modified_at = modified_time.and_then(timestamp);
        let modified_ns = modified_time.and_then(timestamp_nanos);
        let size = (kind == EntryKind::File)
            .then(|| metadata.as_ref().map(|m| m.len()))
            .flatten();

        let mut content_indexed = false;
        let mut content_hash = None;

        if kind == EntryKind::File {
            let file_size = size.unwrap_or(0);
            let indexable = classify_file(item.path(), file_size);
            let wants_content = indexable != IndexableKind::None;
            let known = known_files.get(rel_path);

            // Fast stat-only skip only when nanosecond mtime + size match, content hash
            // exists, and the file wasn't modified in the current clock second (guards
            // against same-second identical-length overwrites on coarse filesystems).
            let recently_touched = modified_at.is_some()
                && scan_start_secs.is_some_and(|now_s| modified_at.unwrap() >= now_s.saturating_sub(1));
            let stat_unchanged = known.is_some_and(|k| {
                k.modified_ns.is_some()
                    && k.modified_ns == modified_ns
                    && k.size == size
                    && (!wants_content || (k.content_indexed && k.content_hash.is_some()))
            }) && !recently_touched;

            if stat_unchanged {
                if let Some(k) = known {
                    content_indexed = k.content_indexed;
                    content_hash = k.content_hash.clone();
                }
            } else if wants_content && scan.chunks.len() < MAX_INDEXED_CHUNKS_PER_FOLDER {
                if let Ok(bytes) = fs::read(item.path()) {
                    let digest = ant3_plugin_api::workspace::digest(&bytes);
                    let hash_unchanged = known.is_some_and(|k| {
                        k.content_indexed && k.content_hash.as_deref() == Some(digest.as_str())
                    });
                    content_hash = Some(digest);
                    if hash_unchanged {
                        content_indexed = true;
                    } else {
                        scan.reindexed_paths.push(rel_path.to_owned());
                        if let Some(text) = extract_text_from_bytes(item.path(), &bytes, indexable)
                        {
                            let remaining =
                                MAX_INDEXED_CHUNKS_PER_FOLDER.saturating_sub(scan.chunks.len());
                            let mut file_chunks = chunk_text(rel_path, &text);
                            if file_chunks.len() > remaining {
                                file_chunks.truncate(remaining);
                                scan.incomplete = true;
                            }
                            if !file_chunks.is_empty() {
                                content_indexed = true;
                                scan.chunks.extend(file_chunks);
                            }
                        }
                    }
                } else {
                    scan.reindexed_paths.push(rel_path.to_owned());
                }
            } else if known.is_none() || known.is_some_and(|k| k.content_indexed) {
                scan.reindexed_paths.push(rel_path.to_owned());
            }
        }

        scan.entries.push(Entry {
            path: rel_path.to_owned(),
            kind,
            modified_at,
            modified_ns,
            size,
            content_indexed,
            content_hash,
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
        DirectoryRequest::Scan { root, known_files } => reply(scan(&root, &known_files)),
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

pub async fn scan_colony_folder(
    root: &str,
    known_files: KnownFiles,
    shutdown: &CancellationToken,
) -> PResult<Scan> {
    isolated(
        DirectoryRequest::Scan {
            root: PathBuf::from(root),
            known_files,
        },
        shutdown,
        SCAN_TIMEOUT,
    )
    .await
}
