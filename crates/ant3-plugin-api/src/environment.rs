//! Shared query and incremental indexing contracts for authorized workspace folders.

use crate::context::RecordScope;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};

pub const CONTEXT_MCP_SERVER: &str = "ant3_colony_environment";
pub const DIRECTORY_ROOTS: usize = 512;
pub const INDEX_ENTRIES: usize = 250_000;
pub const MAX_INDEXED_FILE_BYTES: u64 = 512 * 1024;
pub const MAX_INDEXED_CHUNKS_PER_FOLDER: usize = 50_000;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Search {
    pub query: String,
    pub source: Option<String>,
    pub scope: Option<RecordScope>,
    pub folder_id: Option<String>,
    pub extensions: Vec<String>,
    pub modified_since: Option<i64>,
    pub modified_before: Option<i64>,
    pub kind: Option<String>,
    pub count_only: bool,
    pub offset: usize,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Folder {
    pub id: String,
    pub path: String,
    pub state: String,
    pub indexed_at: Option<i64>,
    pub entry_count: usize,
    pub error: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Entry {
    pub path: String,
    pub kind: EntryKind,
    pub modified_at: Option<i64>,
    #[serde(default)]
    pub modified_ns: Option<i64>,
    #[serde(default)]
    pub size: Option<u64>,
    #[serde(default)]
    pub content_indexed: bool,
    #[serde(default)]
    pub content_hash: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EntryKind {
    Directory,
    File,
}

impl EntryKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Directory => "directory",
            Self::File => "file",
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct FileChunk {
    pub path: String,
    pub chunk_index: usize,
    pub line_start: usize,
    pub line_end: usize,
    pub text: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct KnownFile {
    pub modified_at: Option<i64>,
    #[serde(default)]
    pub modified_ns: Option<i64>,
    pub size: Option<u64>,
    pub content_indexed: bool,
    #[serde(default)]
    pub content_hash: Option<String>,
}

pub type KnownFiles = BTreeMap<String, KnownFile>;

pub struct ScanJob {
    pub id: String,
    pub root: String,
    pub generation: i64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Scan {
    pub entries: Vec<Entry>,
    #[serde(default)]
    pub chunks: Vec<FileChunk>,
    #[serde(default)]
    pub reindexed_paths: Vec<String>,
    pub incomplete: bool,
}

pub fn timestamp(time: SystemTime) -> Option<i64> {
    let seconds = match time.duration_since(UNIX_EPOCH) {
        Ok(duration) => i64::try_from(duration.as_secs()).ok()?,
        Err(error) => -i64::try_from(error.duration().as_secs()).ok()?,
    };
    Some(seconds)
}

pub fn timestamp_nanos(time: SystemTime) -> Option<i64> {
    let nanos = match time.duration_since(UNIX_EPOCH) {
        Ok(duration) => i64::try_from(duration.as_nanos()).ok()?,
        Err(error) => -i64::try_from(error.duration().as_nanos()).ok()?,
    };
    Some(nanos)
}

pub fn skip_directory(path: &Path) -> bool {
    matches!(
        path.file_name().and_then(|name| name.to_str()),
        Some(
            "node_modules"
                | "bower_components"
                | ".pnpm-store"
                | "vendor"
                | "target"
                | ".git"
                | ".hg"
                | ".svn"
                | ".venv"
                | "__pycache__"
                | ".gradle"
                | ".build"
                | "DerivedData"
                | "Pods"
                | ".next"
                | ".nuxt"
                | ".dart_tool"
        )
    )
}
