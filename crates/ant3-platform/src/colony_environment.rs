use crate::store::Store;
use ant3_storage::error::{PResult, fault};
use ant3_storage::now;
use serde::{Deserialize, Serialize};
use std::{
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};
use uuid::Uuid;

use crate::limits::COLONY_INDEX_PAGE as PAGE_SIZE;
use ant3_plugin_api::environment::DIRECTORY_ROOTS as MAX_ROOTS;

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

fn validate_memory(input: MemoryUpdate) -> PResult<(String, String)> {
    let name = input.name.trim();
    if name.is_empty() || name.len() > 160 || name.chars().any(char::is_control) {
        return Err(fault(400, "invalid_colony_memory_name"));
    }
    if input.text.len() > MEMORY_BYTES {
        return Err(fault(400, "colony_memory_too_large"));
    }
    Ok((name.to_owned(), input.text))
}

fn documents(
    rows: Vec<ant3_storage::repositories::colony_environment::MemoryDocumentRecord>,
) -> Vec<MemoryDocument> {
    rows.into_iter()
        .map(|row| MemoryDocument {
            id: row.id,
            name: row.name,
            text: row.text,
            revision: row.revision,
        })
        .collect()
}

impl Store {
    pub fn owner_instructions(&self) -> PResult<Vec<MemoryDocument>> {
        if !self.plugin_enabled("ant3-memory")? {
            return Ok(Vec::new());
        }
        Ok(documents(self.database().manual_memory_documents()?))
    }

    pub fn colony_memory_documents(&self) -> PResult<Vec<MemoryDocument>> {
        Ok(documents(self.database().memory_documents(now())?))
    }

    pub fn update_colony_memory(
        &self,
        id: &str,
        input: MemoryUpdate,
    ) -> PResult<Vec<MemoryDocument>> {
        self.require_plugin_enabled("ant3-memory")?;
        if id != LEGACY_MEMORY_ID && !id.starts_with("learned-") && Uuid::parse_str(id).is_err() {
            return Err(fault(400, "invalid_colony_memory_id"));
        }
        if id.starts_with("learned-") && input.text.trim().is_empty() {
            return Err(fault(409, "colony_memory_changed"));
        }
        let revision = input.revision;
        let (name, text) = validate_memory(input)?;
        Ok(documents(self.database().write_memory_document(
            id,
            &name,
            &text,
            revision,
            false,
            MEMORY_DOCUMENT_LIMIT,
            TOTAL_MEMORY_BYTES,
            now(),
        )?))
    }

    pub fn remove_colony_memory(&self, id: &str, revision: i64) -> PResult<Vec<MemoryDocument>> {
        self.require_plugin_enabled("ant3-memory")?;
        Ok(documents(self.database().remove_memory_document(
            id,
            revision,
            now(),
        )?))
    }

    pub fn colony_memory(&self) -> PResult<String> {
        Ok(self
            .database()
            .legacy_memory(LEGACY_MEMORY_ID)?
            .unwrap_or_default())
    }

    pub fn save_colony_memory(&self, text: &str) -> PResult<()> {
        self.require_plugin_enabled("ant3-memory")?;
        let docs = self.colony_memory_documents()?;
        let name = docs
            .iter()
            .find(|document| document.id == LEGACY_MEMORY_ID)
            .map(|document| document.name.clone())
            .unwrap_or_else(|| {
                std::iter::once("记忆".to_owned())
                    .chain((2..).map(|index| format!("记忆 {index}")))
                    .find(|name| !docs.iter().any(|document| document.name == *name))
                    .unwrap()
            });
        let (name, text) = validate_memory(MemoryUpdate {
            name,
            text: text.into(),
            revision: None,
        })?;
        self.database().write_memory_document(
            LEGACY_MEMORY_ID,
            &name,
            &text,
            None,
            true,
            MEMORY_DOCUMENT_LIMIT,
            TOTAL_MEMORY_BYTES,
            now(),
        )?;
        Ok(())
    }
}

use ant3_plugin_api::environment::Search;
pub use ant3_plugin_api::environment::{Entry, Folder, Scan, ScanJob};

pub fn timestamp(time: SystemTime) -> Option<i64> {
    let seconds = match time.duration_since(UNIX_EPOCH) {
        Ok(duration) => i64::try_from(duration.as_secs()).ok()?,
        Err(error) => -i64::try_from(error.duration().as_secs()).ok()?,
    };
    Some(seconds)
}

impl Store {
    pub fn colony_folders(&self) -> PResult<Vec<Folder>> {
        Ok(self
            .database()
            .colony_folders()?
            .into_iter()
            .map(|row| Folder {
                id: row.id,
                path: row.path,
                state: row.state,
                indexed_at: row.indexed_at,
                entry_count: row.entry_count,
                error: row.error,
            })
            .collect())
    }

    pub fn register_colony_folders(&self, paths: Vec<String>) -> PResult<Vec<Folder>> {
        if paths.is_empty() || paths.len() > MAX_ROOTS {
            return Err(fault(400, "invalid_colony_folder_count"));
        }
        let count = self.database().register_colony_folders(&paths)?;
        if count > MAX_ROOTS {
            return Err(fault(400, "colony_folder_limit"));
        }
        self.colony_folders()
    }

    pub fn queue_colony_scan(&self, id: &str) -> PResult<Vec<Folder>> {
        let updated = self.database().queue_colony_folder(id)?;
        if updated == 0 {
            return Err(fault(404, "colony_folder_not_found"));
        }
        self.colony_folders()
    }

    pub fn remove_colony_folder(&self, id: &str) -> PResult<Vec<Folder>> {
        self.database().delete_colony_folder(id)?;
        self.colony_folders()
    }

    pub fn colony_environment_search(&self, search: &Search) -> PResult<serde_json::Value> {
        self.require_plugin_enabled("ant3-knowledge")?;
        if search.extensions.len() > 64
            || search
                .extensions
                .iter()
                .any(|ext| ext.is_empty() || ext.len() > 32 || ext.contains('/'))
            || search
                .kind
                .as_deref()
                .is_some_and(|kind| !matches!(kind, "directory" | "file"))
            || search.query.len() > crate::limits::COLONY_SEARCH_QUERY_BYTES
            || search.offset > i64::MAX as usize - PAGE_SIZE
        {
            return Err(fault(400, "invalid_colony_search"));
        }
        let extensions: Vec<_> = search
            .extensions
            .iter()
            .map(|s| s.trim_start_matches('.').to_ascii_lowercase())
            .collect();
        if extensions.iter().any(String::is_empty) {
            return Err(fault(400, "invalid_colony_search"));
        }
        let extensions = serde_json::to_string(&extensions)?;
        self.database().colony_search(
            search.folder_id.as_deref(),
            search.query.trim(),
            search.kind.as_deref(),
            search.modified_since,
            search.modified_before,
            &extensions,
            search.count_only,
            PAGE_SIZE,
            search.offset,
        )
    }

    pub fn search_colony_environment_for_run(
        &self,
        run: &str,
        search: &Search,
    ) -> PResult<serde_json::Value> {
        self.database().active_board_scope(run)?;
        self.colony_environment_search(search)
    }

    pub fn recover_colony_scans(&self) -> PResult<()> {
        self.database().recover_colony_scans()
    }

    pub fn take_colony_scan(&self) -> PResult<Option<ScanJob>> {
        Ok(self.database().take_colony_scan()?.map(|row| ScanJob {
            id: row.id,
            root: row.root,
            generation: row.generation,
        }))
    }

    pub fn finish_colony_scan(
        &self,
        job: ScanJob,
        result: Result<Scan, &'static str>,
    ) -> PResult<()> {
        let (state, error) = match &result {
            Ok(scan) if scan.incomplete => ("partial", Some("colony_scan_incomplete")),
            Ok(_) => ("ready", None),
            Err(error) => ("failed", Some(*error)),
        };
        let (indexed_at, entries) = match &result {
            Ok(scan) => (
                Some(timestamp(SystemTime::now())),
                scan.entries
                    .iter()
                    .map(|entry| (entry.path.clone(), entry.kind.as_str(), entry.modified_at))
                    .collect::<Vec<_>>(),
            ),
            Err(_) => (None, Vec::new()),
        };
        self.database().finish_colony_scan(
            &ant3_storage::repositories::colony_environment::ScanJobRecord {
                id: job.id.clone(),
                root: job.root.clone(),
                generation: job.generation,
            },
            state,
            error,
            indexed_at.flatten(),
            &entries,
        )?;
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
