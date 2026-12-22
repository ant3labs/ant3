use ant3_storage::error::{PResult, fault};
use ant3_storage::now;
use crate::store::Store;
use serde::{Deserialize, Serialize};
use std::{path::Path, time::{SystemTime, UNIX_EPOCH}};
use uuid::Uuid;

use crate::limits::COLONY_DIRECTORY_ROOTS as MAX_ROOTS;
use crate::limits::COLONY_INDEX_PAGE as PAGE_SIZE;

const MEMORY_BYTES: usize = 8 * 1024;
const TOTAL_MEMORY_BYTES: usize = 32 * 1024;
const MEMORY_DOCUMENT_LIMIT: usize = 32;
const LEGACY_MEMORY_ID: &str = "legacy";

#[derive(Debug, Serialize, Deserialize)]
pub struct MemoryDocument {
    pub id: String,
    pub name: String,
    pub text: String,
    pub revision: i64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MemoryUpdate {
    pub name: String,
    pub text: String,
    pub revision: Option<i64>,
}

fn manual_documents(tx: &rusqlite::Transaction<'_>) -> PResult<Vec<MemoryDocument>> {
    Ok(ant3_storage::repositories::colony_environment::manual_memory_documents(tx)?
        .into_iter()
        .map(|row| MemoryDocument { id: row.id, name: row.name, text: row.text, revision: row.revision })
        .collect())
}

fn memory_documents(tx: &rusqlite::Transaction<'_>) -> PResult<Vec<MemoryDocument>> {
    Ok(ant3_storage::repositories::colony_environment::memory_documents(tx, now())?
        .into_iter()
        .map(|row| MemoryDocument { id: row.id, name: row.name, text: row.text, revision: row.revision })
        .collect())
}

fn write_memory(
    tx: &rusqlite::Transaction<'_>,
    id: &str,
    input: MemoryUpdate,
    legacy: bool,
) -> PResult<Vec<MemoryDocument>> {
    let name = input.name.trim();
    if name.is_empty() || name.len() > 160 || name.chars().any(char::is_control) {
        return Err(fault(400, "invalid_colony_memory_name"));
    }
    if input.text.len() > MEMORY_BYTES {
        return Err(fault(400, "colony_memory_too_large"));
    }
    if id.starts_with("learned-") {
        if input.text.trim().is_empty()
            || ant3_storage::repositories::colony_environment::update_learned_memory(
                tx, id, name, &input.text, input.revision,
            )? != 1
        {
            return Err(fault(409, "colony_memory_changed"));
        }
        return memory_documents(tx);
    }
    let documents = manual_documents(tx)?;
    let existing = documents.iter().find(|document| document.id == id);
    if existing.is_some_and(|document| document.name == name && document.text == input.text) {
        return memory_documents(tx);
    }
    if !legacy && existing.map(|document| document.revision) != input.revision {
        return Err(fault(409, "colony_memory_changed"));
    }
    if documents
        .iter()
        .any(|document| document.id != id && document.name.eq_ignore_ascii_case(name))
    {
        return Err(fault(409, "colony_memory_name_taken"));
    }
    let remaining = documents.iter().filter(|document| document.id != id);
    if remaining.clone().count() >= MEMORY_DOCUMENT_LIMIT
        || remaining
            .map(|document| document.name.len() + document.text.len())
            .sum::<usize>()
            + name.len()
            + input.text.len()
            > TOTAL_MEMORY_BYTES
    {
        return Err(fault(400, "colony_memory_limit"));
    }
    ant3_storage::repositories::colony_environment::insert_memory_document(tx, id, name, &input.text)?;
    memory_documents(tx)
}

impl Store {
    pub fn owner_instructions(&self) -> PResult<Vec<MemoryDocument>> {
        Ok(self.database().manual_memory_documents()?.into_iter().map(|row| MemoryDocument { id: row.id, name: row.name, text: row.text, revision: row.revision }).collect())
    }

    pub fn colony_memory_documents(&self) -> PResult<Vec<MemoryDocument>> {
        Ok(self.database().memory_documents(now())?.into_iter().map(|row| MemoryDocument { id: row.id, name: row.name, text: row.text, revision: row.revision }).collect())
    }

    pub fn update_colony_memory(
        &self,
        id: &str,
        input: MemoryUpdate,
    ) -> PResult<Vec<MemoryDocument>> {
        if id != LEGACY_MEMORY_ID && !id.starts_with("learned-") && Uuid::parse_str(id).is_err() {
            return Err(fault(400, "invalid_colony_memory_id"));
        }
        self.transaction(|tx| write_memory(tx, id, input, false))
    }

    pub fn remove_colony_memory(&self, id: &str, revision: i64) -> PResult<Vec<MemoryDocument>> {
        self.transaction(|tx| {
            if id.starts_with("learned-") {
                let changed = ant3_storage::repositories::colony_environment::clear_learned_memory(tx, id, revision)?;
                if changed == 0 && ant3_storage::repositories::colony_environment::learned_memory_exists(tx, id)? {
                    return Err(fault(409,"colony_memory_changed"));
                }
                return memory_documents(tx);
            }
            let current = ant3_storage::repositories::colony_environment::memory_revision(tx, id)?;
            if current.is_some_and(|current| current != revision) {
                return Err(fault(409, "colony_memory_changed"));
            }
            ant3_storage::repositories::colony_environment::delete_memory_document(tx, id)?;
            memory_documents(tx)
        })
    }

    pub fn colony_memory(&self) -> PResult<String> {
        Ok(self.database().legacy_memory(LEGACY_MEMORY_ID)?.unwrap_or_default())
    }

    pub fn save_colony_memory(&self, text: &str) -> PResult<()> {
        self.transaction(|tx| {
            let documents = memory_documents(tx)?;
            let name = documents
                .iter()
                .find(|document| document.id == LEGACY_MEMORY_ID)
                .map(|document| document.name.clone())
                .unwrap_or_else(|| {
                    std::iter::once("记忆".to_owned())
                        .chain((2..).map(|index| format!("记忆 {index}")))
                        .find(|name| !documents.iter().any(|document| document.name == *name))
                        .unwrap()
                });
            write_memory(
                tx,
                LEGACY_MEMORY_ID,
                MemoryUpdate {
                    name,
                    text: text.into(),
                    revision: None,
                },
                true,
            )?;
            Ok(())
        })
    }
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

#[derive(Debug, Serialize)]
pub struct Entry {
    pub path: String,
    pub kind: &'static str,
    pub modified_at: Option<i64>,
}

use ant3_plugin_api::environment::Search;

pub struct ScanJob {
    id: String,
    pub root: String,
    generation: i64,
}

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

impl Store {
    pub fn colony_folders(&self) -> PResult<Vec<Folder>> {
        self.transaction(|tx| {
            Ok(ant3_storage::repositories::colony_environment::folders(tx)?
                .into_iter()
                .map(|row| Folder { id: row.id, path: row.path, state: row.state, indexed_at: row.indexed_at, entry_count: row.entry_count, error: row.error })
                .collect())
        })
    }

    pub fn register_colony_folders(&self, paths: Vec<String>) -> PResult<Vec<Folder>> {
        if paths.is_empty() || paths.len() > MAX_ROOTS {
            return Err(fault(400, "invalid_colony_folder_count"));
        }
        self.transaction(|tx| {
            let count = ant3_storage::repositories::colony_environment::register_folders(tx, &paths)?;
            if count > MAX_ROOTS { return Err(fault(400, "colony_folder_limit")); }
            Ok(())
        })?;
        self.colony_folders()
    }

    pub fn queue_colony_scan(&self, id: &str) -> PResult<Vec<Folder>> {
        let updated = self.transaction(|tx| ant3_storage::repositories::colony_environment::queue_folder(tx, id))?;
        if updated == 0 {
            return Err(fault(404, "colony_folder_not_found"));
        }
        self.colony_folders()
    }

    pub fn remove_colony_folder(&self, id: &str) -> PResult<Vec<Folder>> {
        self.transaction(|tx| ant3_storage::repositories::colony_environment::delete_folder(tx, id))?;
        self.colony_folders()
    }

    pub fn colony_environment_search(&self, search: &Search) -> PResult<serde_json::Value> {
        if search.extensions.len() > 64
            || search.extensions.iter().any(|ext| ext.is_empty() || ext.len()>32 || ext.contains('/'))
            || search.kind.as_deref().is_some_and(|kind| !matches!(kind, "directory" | "file"))
            || search.query.len() > crate::limits::COLONY_SEARCH_QUERY_BYTES
            || search.offset > i64::MAX as usize - PAGE_SIZE
        {
            return Err(fault(400, "invalid_colony_search"));
        }
        let extensions: Vec<_> = search.extensions.iter().map(|s| s.trim_start_matches('.').to_ascii_lowercase()).collect();
        if extensions.iter().any(String::is_empty) { return Err(fault(400, "invalid_colony_search")); }
        let extensions = serde_json::to_string(&extensions)?;
        self.transaction(|tx| ant3_storage::repositories::colony_environment::search(
            tx, search.folder_id.as_deref(), search.query.trim(), search.kind.as_deref(),
            search.modified_since, search.modified_before, &extensions, search.count_only,
            PAGE_SIZE, search.offset,
        ))
    }

    pub fn search_colony_environment_for_run(
        &self,
        run: &str,
        search: &Search,
    ) -> PResult<serde_json::Value> {
        self.board_transaction(|transaction| {
            crate::board::active_scope(transaction, run)?;
            Ok(())
        })?;
        self.colony_environment_search(search)
    }

    pub fn recover_colony_scans(&self) -> PResult<()> {
        self.transaction(ant3_storage::repositories::colony_environment::recover_scans)
    }

    pub fn take_colony_scan(&self) -> PResult<Option<ScanJob>> {
        self.transaction(|tx| {
            Ok(ant3_storage::repositories::colony_environment::take_scan(tx)?
                .map(|row| ScanJob { id: row.id, root: row.root, generation: row.generation }))
        })
    }

    pub fn finish_colony_scan(&self, job: ScanJob, result: Result<Scan, &'static str>) -> PResult<()> {
        let (state, error) = match &result {
            Ok(scan) if scan.incomplete => ("partial", Some("colony_scan_incomplete")),
            Ok(_) => ("ready", None),
            Err(error) => ("failed", Some(*error)),
        };
        let (indexed_at, entries) = match &result {
            Ok(scan) => (
                Some(timestamp(SystemTime::now())),
                scan.entries.iter().map(|entry| (entry.path.clone(), entry.kind, entry.modified_at)).collect::<Vec<_>>(),
            ),
            Err(_) => (None, Vec::new()),
        };
        self.transaction(|tx| {
            ant3_storage::repositories::colony_environment::finish_scan(
                tx,
                &ant3_storage::repositories::colony_environment::ScanJobRecord {
                    id: job.id.clone(), root: job.root.clone(), generation: job.generation,
                },
                state,
                error,
                indexed_at.flatten(),
                &entries,
            )
        })?;
        Ok(())
    }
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
    ) || [
        ".cargo/registry",
        ".cargo/git",
        ".yarn/cache",
        ".yarn/unplugged",
        "go/pkg/mod",
    ]
    .iter()
    .any(|suffix| path.ends_with(suffix))
}
