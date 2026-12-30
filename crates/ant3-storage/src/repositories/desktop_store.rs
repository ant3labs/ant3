//! Read-only helpers for the native desktop client's file-backed store.
//!
//! Layout under `<desktop_dir>/desktop-store/`:
//! - `preferences.json`: JSON object mapping preference key -> raw string value.
//! - `imported-sessions/index.json`: array of session metadata (`provider_id`, `source`, `id`,
//!   `project`, `modified_at`, `title`, `file`).
//! - `imported-sessions/blobs/<file>`: raw JSON array string of messages (`[{role, text}, ...]`).

use crate::PResult;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap},
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
};

pub const STORE_DIR_NAME: &str = "desktop-store";
pub const PREFERENCES_FILE: &str = "preferences.json";
pub const IMPORTED_SESSIONS_DIR: &str = "imported-sessions";
pub const IMPORTED_INDEX_FILE: &str = "index.json";
pub const IMPORTED_BLOBS_DIR: &str = "blobs";

/// Returns `<dir>/desktop-store` given either a directory path or a database file path inside it.
pub fn store_dir(base: &Path) -> Option<PathBuf> {
    if base == Path::new(":memory:") {
        return None;
    }
    let dir = if base.file_name().and_then(|n| n.to_str()) == Some("ant3.db")
        || base.extension().and_then(|e| e.to_str()) == Some("db")
        || base.extension().and_then(|e| e.to_str()) == Some("sqlite")
    {
        base.parent()?
    } else {
        base
    };
    Some(dir.join(STORE_DIR_NAME))
}

pub fn preferences_path(base: &Path) -> Option<PathBuf> {
    Some(store_dir(base)?.join(PREFERENCES_FILE))
}

pub fn read_preference(base: &Path, key: &str) -> anyhow::Result<Option<Option<String>>> {
    let Some(path) = preferences_path(base) else {
        return Ok(None);
    };
    let bytes = match fs::read(&path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    let map: BTreeMap<String, String> = serde_json::from_slice(&bytes)?;
    Ok(Some(map.get(key).cloned()))
}

#[derive(Deserialize)]
struct StoredImportedSessionMeta {
    provider_id: String,
    source: String,
    id: String,
    project: String,
    modified_at: i64,
    title: String,
    file: String,
}

#[derive(Deserialize)]
struct StoredImportedMessage {
    #[serde(default)]
    role: String,
    #[serde(default)]
    text: String,
}

fn imported_sessions_dir(base: &Path) -> Option<PathBuf> {
    Some(store_dir(base)?.join(IMPORTED_SESSIONS_DIR))
}

fn load_imported_index(base: &Path) -> PResult<Option<(PathBuf, Vec<StoredImportedSessionMeta>)>> {
    let Some(dir) = imported_sessions_dir(base) else {
        return Ok(None);
    };
    let index_path = dir.join(IMPORTED_INDEX_FILE);
    let bytes = match fs::read(&index_path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(crate::error::fault(
                500,
                &format!("imported_history_read_failed: {error}"),
            ));
        }
    };
    let entries: Vec<StoredImportedSessionMeta> = serde_json::from_slice(&bytes)
        .map_err(|error| crate::error::fault(500, &format!("imported_history_invalid: {error}")))?;
    Ok(Some((dir, entries)))
}

fn read_blob_messages(dir: &Path, file: &str) -> Vec<StoredImportedMessage> {
    if file.is_empty() || file.contains('/') || file.contains('\\') || file.contains("..") {
        return Vec::new();
    }
    let path = dir.join(IMPORTED_BLOBS_DIR).join(file);
    let Ok(bytes) = fs::read(path) else {
        return Vec::new();
    };
    serde_json::from_slice(&bytes).unwrap_or_default()
}

pub fn has_imported_history(base: &Path) -> PResult<Option<bool>> {
    let Some((_, entries)) = load_imported_index(base)? else {
        return Ok(None);
    };
    Ok(Some(!entries.is_empty()))
}

pub fn search_imported_history(
    base: &Path,
    query: &str,
    project: Option<&str>,
) -> PResult<Option<Value>> {
    let Some((dir, entries)) = load_imported_index(base)? else {
        return Ok(None);
    };
    let query_lower = query.to_lowercase();
    let project_lower = project.map(str::to_lowercase);

    struct MatchRow {
        provider_id: String,
        source: String,
        session_id: String,
        title: String,
        project: String,
        modified_at: i64,
        message_index: usize,
        role: String,
        excerpt: String,
    }

    let mut best_by_session: HashMap<(String, String), MatchRow> = HashMap::new();

    for entry in entries {
        if let Some(ref project_filter) = project_lower
            && !entry.project.to_lowercase().contains(project_filter)
        {
            continue;
        }
        let messages = read_blob_messages(&dir, &entry.file);
        for (idx, msg) in messages.iter().enumerate().rev() {
            let text_lower = msg.text.to_lowercase();
            let Some(byte_pos) = text_lower.find(&query_lower) else {
                continue;
            };
            let char_pos = text_lower[..byte_pos].chars().count();
            let start_char = char_pos.saturating_sub(160);
            let excerpt: String = msg.text.chars().skip(start_char).take(480).collect();
            let candidate = MatchRow {
                provider_id: entry.provider_id.clone(),
                source: entry.source.clone(),
                session_id: entry.id.clone(),
                title: entry.title.clone(),
                project: entry.project.clone(),
                modified_at: entry.modified_at,
                message_index: idx,
                role: msg.role.clone(),
                excerpt,
            };
            let key = (entry.source.clone(), entry.id.clone());
            let replace = match best_by_session.get(&key) {
                None => true,
                Some(existing) => {
                    (
                        candidate.modified_at,
                        candidate.message_index,
                        std::cmp::Reverse(&candidate.provider_id),
                    ) > (
                        existing.modified_at,
                        existing.message_index,
                        std::cmp::Reverse(&existing.provider_id),
                    )
                }
            };
            if replace {
                best_by_session.insert(key, candidate);
            }
            break;
        }
    }

    let mut matches: Vec<MatchRow> = best_by_session.into_values().collect();
    matches.sort_by(|a, b| {
        b.modified_at
            .cmp(&a.modified_at)
            .then_with(|| a.source.cmp(&b.source))
            .then_with(|| a.session_id.cmp(&b.session_id))
    });
    matches.truncate(8);

    let rows: Vec<Value> = matches
        .into_iter()
        .map(|row| {
            json!({
                "session": {
                    "provider_id": row.provider_id,
                    "source": row.source,
                    "session_id": row.session_id,
                },
                "title": row.title,
                "project": row.project,
                "modified_at": row.modified_at,
                "message_index": row.message_index as i64,
                "role": row.role,
                "excerpt": row.excerpt,
            })
        })
        .collect();
    Ok(Some(json!({ "matches": rows })))
}

pub fn read_imported_history(
    base: &Path,
    provider_id: &str,
    source: &str,
    session_id: &str,
    message_index: u32,
) -> PResult<Option<Value>> {
    let Some((dir, entries)) = load_imported_index(base)? else {
        return Ok(None);
    };
    let mut result = json!({
        "messages": [],
        "session": {
            "provider_id": provider_id,
            "source": source,
            "session_id": session_id,
        }
    });
    if let Some(entry) = entries.into_iter().find(|entry| {
        entry.provider_id == provider_id
            && entry.source == source
            && entry.id == session_id
    }) {
        let messages = read_blob_messages(&dir, &entry.file);
        let start = message_index.saturating_sub(2) as usize;
        let end = message_index.saturating_add(2) as usize;
        let mut selected = Vec::new();
        for (idx, msg) in messages.into_iter().enumerate() {
            if idx >= start && idx <= end {
                selected.push(json!({
                    "message_index": idx as i64,
                    "role": msg.role,
                    "text": msg.text,
                    "truncated": false,
                }));
            }
        }
        if !selected.is_empty() {
            result["title"] = entry.title.into();
            result["project"] = entry.project.into();
            result["messages"] = selected.into();
        }
    }
    Ok(Some(result))
}
