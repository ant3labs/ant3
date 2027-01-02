//! Host-owned authorized workspace folders and unified Run context collection.
use crate::plugin_fault::plugin_fault;
use crate::store::Store;
use ant3_plugin_api::context::{ContextContribution, RunContextRequest};
use ant3_plugin_api::environment::{DIRECTORY_ROOTS as MAX_ROOTS, KnownFiles, Search};
use ant3_storage::error::PResult;
use serde_json::Value;
use std::time::{SystemTime, UNIX_EPOCH};

pub use ant3_memory::{MemoryDocument, MemoryUpdate};
pub use ant3_plugin_api::environment::{Entry, Folder, Scan, ScanJob};

pub fn timestamp(time: SystemTime) -> Option<i64> {
    let seconds = match time.duration_since(UNIX_EPOCH) {
        Ok(duration) => i64::try_from(duration.as_secs()).ok()?,
        Err(error) => -i64::try_from(error.duration().as_secs()).ok()?,
    };
    Some(seconds)
}

impl Store {
    /// Collect Run context contributions from all active context plugins
    /// (`ant3-memory`, `ant3-knowledge`) under the run's scope mode.
    pub fn collect_run_context(&self, request: &RunContextRequest) -> PResult<ContextContribution> {
        if request.is_audit {
            return Ok(ContextContribution::default());
        }
        let mut combined = ContextContribution::default();
        if let Ok(memory) = self.collect_memory_context(request.mode, &request.query) {
            combined.merge(memory);
        }
        if let Ok(knowledge) = self.collect_knowledge_context(request.mode, &request.query) {
            combined.merge(knowledge);
        }
        Ok(combined)
    }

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

    pub fn colony_folder_known_files(&self, folder_id: &str) -> PResult<KnownFiles> {
        self.database().colony_folder_known_files(folder_id)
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
        let (indexed_at, scan_ref) = match &result {
            Ok(scan) => (Some(timestamp(SystemTime::now())), Some(scan)),
            Err(_) => (None, None),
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
            scan_ref,
        )?;
        Ok(())
    }
}

pub fn skip_directory(path: &std::path::Path) -> bool {
    ant3_plugin_api::environment::skip_directory(path)
        || [
            ".cargo/registry",
            ".cargo/git",
            ".yarn/cache",
            ".yarn/unplugged",
            "go/pkg/mod",
        ]
        .iter()
        .any(|suffix| path.ends_with(suffix))
}
