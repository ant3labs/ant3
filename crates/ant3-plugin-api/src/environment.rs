//! Shared query contract for the indexed execution environment.

use serde::{Deserialize, Serialize};
use std::{path::Path, time::{SystemTime, UNIX_EPOCH}};

#[derive(Clone, Debug, Serialize, Deserialize)]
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

impl Default for Search {
    fn default() -> Self {
        Self {
            query: String::new(),
            folder_id: None,
            extensions: Vec::new(),
            modified_since: None,
            modified_before: None,
            kind: None,
            count_only: false,
            offset: 0,
        }
    }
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
        Some("node_modules" | "bower_components" | ".pnpm-store" | "vendor" | "target" | ".git" | ".hg" | ".svn" | ".venv" | "__pycache__" | ".gradle" | ".build" | "DerivedData" | "Pods" | ".next")
    )
}
