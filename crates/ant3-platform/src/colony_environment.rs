use crate::learning::MemoryStorage;
use crate::plugin_fault::plugin_fault;
use crate::store::Store;
use ant3_plugin_api::environment::Search;
use ant3_storage::error::PResult;
use ant3_storage::now;
use serde_json::Value;
use std::time::{SystemTime, UNIX_EPOCH};

pub use ant3_memory::{MemoryDocument, MemoryUpdate};
use ant3_plugin_api::environment::DIRECTORY_ROOTS as MAX_ROOTS;
pub use ant3_plugin_api::environment::{Entry, Folder, Scan, ScanJob};

impl Store {
    pub fn owner_instructions(&self) -> PResult<Vec<MemoryDocument>> {
        if !self.contribution_active("action", "memory.recall")? {
            return Ok(Vec::new());
        }
        ant3_memory::owner_instructions(&MemoryStorage { store: self }).map_err(plugin_fault)
    }

    pub fn colony_memory_documents(&self) -> PResult<Vec<MemoryDocument>> {
        self.memory_documents(now())
    }

    pub fn update_colony_memory(
        &self,
        id: &str,
        input: MemoryUpdate,
    ) -> PResult<Vec<MemoryDocument>> {
        self.require_contribution_active("action", "memory.documents.write")?;
        ant3_memory::update_colony_memory(&MemoryStorage { store: self }, id, input, now())
            .map_err(plugin_fault)
    }

    pub fn remove_colony_memory(&self, id: &str, revision: i64) -> PResult<Vec<MemoryDocument>> {
        self.require_contribution_active("action", "memory.documents.write")?;
        ant3_memory::remove_colony_memory(&MemoryStorage { store: self }, id, revision, now())
            .map_err(plugin_fault)
    }

    pub fn colony_memory(&self) -> PResult<String> {
        ant3_memory::colony_memory(&MemoryStorage { store: self }).map_err(plugin_fault)
    }

    pub fn save_colony_memory(&self, text: &str) -> PResult<()> {
        self.require_contribution_active("action", "memory.documents.write")?;
        ant3_memory::save_colony_memory(&MemoryStorage { store: self }, text, now())
            .map_err(plugin_fault)
    }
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
            return Err(ant3_storage::error::fault(
                400,
                "invalid_colony_folder_count",
            ));
        }
        let count = self.database().register_colony_folders(&paths)?;
        if count > MAX_ROOTS {
            return Err(ant3_storage::error::fault(400, "colony_folder_limit"));
        }
        self.colony_folders()
    }

    pub fn queue_colony_scan(&self, id: &str) -> PResult<Vec<Folder>> {
        let updated = self.database().queue_colony_folder(id)?;
        if updated == 0 {
            return Err(ant3_storage::error::fault(404, "colony_folder_not_found"));
        }
        self.colony_folders()
    }

    pub fn remove_colony_folder(&self, id: &str) -> PResult<Vec<Folder>> {
        self.database().delete_colony_folder(id)?;
        self.colony_folders()
    }

    pub fn colony_environment_search(&self, search: &Search) -> PResult<Value> {
        self.require_contribution_active("action", "knowledge.environment_search")?;
        ant3_knowledge::colony_environment_search(
            &crate::colony_knowledge::KnowledgeStorage { store: self },
            search,
        )
        .map_err(plugin_fault)
    }

    pub fn authorize_colony_environment_run(&self, run: &str) -> PResult<()> {
        if self.database().active_board_scope(run).is_ok()
            || self.database().direct_run_active(run)?
        {
            Ok(())
        } else {
            Err(ant3_storage::error::fault(403, "board_claim_required"))
        }
    }

    pub fn search_colony_environment_for_run(&self, run: &str, search: &Search) -> PResult<Value> {
        self.authorize_colony_environment_run(run)?;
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

pub fn skip_directory(path: &std::path::Path) -> bool {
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
