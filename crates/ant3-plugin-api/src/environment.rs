//! Shared query contract for the indexed execution environment.

use serde::{Deserialize, Serialize};
use std::{
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};

pub const CONTEXT_MCP_SERVER: &str = "ant3_colony_environment";
pub const DIRECTORY_ROOTS: usize = 512;
pub const INDEX_ENTRIES: usize = 250_000;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Search {
    pub query: String,
    pub folder_id: Option<String>,
    pub extensions: Vec<String>,
    pub modified_since: Option<i64>,
    pub modified_before: Option<i64>,
    pub kind: Option<String>,
    pub count_only: bool,
    pub offset: usize,
}

#[derive(Debug, Serialize)]
pub struct Folder {
    pub id: String,
    pub path: String,
    pub state: String,
    pub indexed_at: Option<i64>,
    pub entry_count: usize,
    pub error: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Entry {
    pub path: String,
    pub kind: EntryKind,
    pub modified_at: Option<i64>,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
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

pub struct ScanJob {
    pub id: String,
    pub root: String,
    pub generation: i64,
}

#[derive(Serialize, Deserialize)]
pub struct Scan {
    pub entries: Vec<Entry>,
    pub incomplete: bool,
}

pub fn timestamp(time: SystemTime) -> Option<i64> {
    let seconds = match time.duration_since(UNIX_EPOCH) {
        Ok(duration) => i64::try_from(duration.as_secs()).ok()?,
        Err(error) => -i64::try_from(error.duration().as_secs()).ok()?,
    };
    Some(seconds)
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
        )
    )
}

/// Run-scoped service for the indexed environment tool.
pub trait SearchHost: Send + Sync {
    fn folders(&self) -> crate::Result<Vec<Folder>>;
    fn authorize_run(&self, run: &str) -> crate::Result<()>;
    fn search(&self, run: &str, query: &Search) -> crate::Result<serde_json::Value>;
}
