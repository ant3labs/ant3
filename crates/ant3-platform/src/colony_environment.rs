//! Host-owned authorized workspace folders, generic ContextContributor pipeline,
//! and context plugin assembly for Worker Runs.
use crate::colony_knowledge::KnowledgeContextContributor;
use crate::learning::MemoryContextContributor;
use crate::plugin_fault::plugin_fault;
use crate::store::Store;
use ant3_plugin_api::Plugin;
use ant3_plugin_api::context::{
    ContextContribution, ContextContributor, ContextPluginBundle, ContextSelectionRequest,
    KnowledgeSaveInput, KnowledgeToolHost, MemorySaveInput, MemoryToolHost, RecordScope,
    RunContextRequest, RunScopeMode,
};
use ant3_plugin_api::environment::{DIRECTORY_ROOTS as MAX_ROOTS, KnownFiles, Search};
use ant3_plugin_api::history::{Lookup, LookupHost};
use ant3_storage::error::{PResult, fault};
use serde_json::Value;
use std::collections::BTreeSet;
use std::sync::Arc;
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

#[derive(Clone)]
struct PlatformKnowledgeToolHost {
    store: Store,
}

impl KnowledgeToolHost for PlatformKnowledgeToolHost {
    fn folders(&self) -> ant3_plugin_api::Result<Vec<Folder>> {
        self.store
            .colony_folders()
            .map_err(|error| error.1.to_owned())
    }

    fn authorize_run(&self, run: &str) -> ant3_plugin_api::Result<()> {
        self.store
            .authorize_colony_environment_run(run)
            .map_err(|error| error.1.to_owned())
    }

    fn search_knowledge(
        &self,
        run: &str,
        mode: RunScopeMode,
        query: &Search,
    ) -> ant3_plugin_api::Result<Value> {
        self.store
            .search_knowledge_for_run(run, mode, query)
            .map_err(|error| error.1.to_owned())
    }

    fn read_knowledge(
        &self,
        run: &str,
        mode: RunScopeMode,
        id: &str,
    ) -> ant3_plugin_api::Result<Value> {
        self.store
            .read_knowledge_for_run(run, mode, id)
            .map_err(|error| error.1.to_owned())
    }

    fn save_knowledge(
        &self,
        run: &str,
        mode: RunScopeMode,
        input: KnowledgeSaveInput<'_>,
    ) -> ant3_plugin_api::Result<Value> {
        self.store
            .save_knowledge_for_run(run, mode, input)
            .map_err(|error| error.1.to_owned())
    }
}

#[derive(Clone)]
struct PlatformMemoryToolHost {
    store: Store,
}

impl MemoryToolHost for PlatformMemoryToolHost {
    fn search_memories(
        &self,
        run: &str,
        mode: RunScopeMode,
        query: &str,
        scope: Option<RecordScope>,
        limit: usize,
    ) -> ant3_plugin_api::Result<Value> {
        self.store
            .search_memories_for_run(run, mode, query, scope, limit)
            .map_err(|error| error.1.to_owned())
    }

    fn read_memory(
        &self,
        run: &str,
        mode: RunScopeMode,
        id: &str,
    ) -> ant3_plugin_api::Result<Value> {
        self.store
            .read_memory_for_run(run, mode, id)
            .map_err(|error| error.1.to_owned())
    }

    fn save_memory(
        &self,
        run: &str,
        mode: RunScopeMode,
        input: MemorySaveInput<'_>,
    ) -> ant3_plugin_api::Result<Value> {
        self.store
            .save_memory_for_run(run, mode, input)
            .map_err(|error| error.1.to_owned())
    }
}

#[derive(Clone)]
struct PlatformHistoryHost {
    store: Store,
}

impl LookupHost for PlatformHistoryHost {
    fn has_history(&self) -> ant3_plugin_api::Result<bool> {
        self.store
            .has_imported_history()
            .map_err(|error| error.1.to_owned())
    }

    fn lookup(&self, run: &str, query: Lookup) -> ant3_plugin_api::Result<Value> {
        self.store
            .lookup_imported_history(run, query)
            .map_err(|error| error.1.to_owned())
    }
}

impl Store {
    /// Registered Run context contributors. New memory/knowledge backends plug in here
    /// without changing `collect_run_context` or `ant3-worker`.
    fn context_contributors(&self) -> Vec<Box<dyn ContextContributor + '_>> {
        vec![
            Box::new(MemoryContextContributor { store: self }),
            Box::new(KnowledgeContextContributor { store: self }),
        ]
    }

    /// Collect Run context contributions generically from all registered contributors.
    pub fn collect_run_context(&self, request: &RunContextRequest) -> PResult<ContextContribution> {
        if request.is_audit {
            return Ok(ContextContribution::default());
        }
        let mut combined = ContextContribution::default();
        for contributor in self.context_contributors() {
            if let Ok(part) = contributor.contribute(request) {
                combined.merge(part);
            }
        }
        Ok(combined)
    }

    /// Assemble all active context plugins (`ant3-knowledge`, `ant3-memory`), allowed tool
    /// names, and prompt guidance behind opaque `Arc<dyn Plugin>` handles for `ant3-worker`.
    pub fn context_bundle_for_run(
        &self,
        run: &str,
        request: &ContextSelectionRequest,
        folder_guidance_template: &str,
        allow: &dyn Fn(&str) -> bool,
    ) -> PResult<ContextPluginBundle> {
        let has_folders = self
            .colony_folders()
            .is_ok_and(|folders| !folders.is_empty());
        if request.audit {
            return Ok(ContextPluginBundle {
                has_folders,
                ..ContextPluginBundle::default()
            });
        }

        let mut plugins: Vec<Arc<dyn Plugin>> = Vec::new();
        let mut allowed_tools = BTreeSet::new();
        let mut guidance = String::new();

        // Knowledge plugin tools & guidance.
        let knowledge_read = self
            .contribution_active("tool", ant3_knowledge::TOOL_NAME)
            .unwrap_or(false)
            && allow(ant3_knowledge::TOOL_NAME);
        if knowledge_read {
            let host = Arc::new(PlatformKnowledgeToolHost {
                store: self.clone(),
            });
            guidance.push_str(
                &ant3_knowledge::guidance(host.as_ref(), request.external, folder_guidance_template)
                    .map_err(|error| fault(500, &error))?,
            );
            allowed_tools.insert(ant3_knowledge::TOOL_NAME.into());
            if allow(ant3_knowledge::TOOL_READ) {
                allowed_tools.insert(ant3_knowledge::TOOL_READ.into());
            }
            if self
                .contribution_active("tool", ant3_knowledge::TOOL_SAVE)
                .unwrap_or(false)
                && allow(ant3_knowledge::TOOL_SAVE)
            {
                allowed_tools.insert(ant3_knowledge::TOOL_SAVE.into());
            }
            plugins.push(Arc::new(ant3_knowledge::plugin(host, run, request.mode)));
        }

        // Memory & imported history plugin tools & guidance.
        let memory_read = self
            .contribution_active("tool", ant3_memory::TOOL_SEARCH)
            .unwrap_or(false)
            && allow(ant3_memory::TOOL_SEARCH);
        let history_adapter = Arc::new(PlatformHistoryHost {
            store: self.clone(),
        });
        let history_enabled = (request.target || (request.external && request.board))
            && self
                .contribution_active("tool", ant3_memory::TOOL_NAME)
                .unwrap_or(false)
            && ant3_memory::history_available(history_adapter.as_ref())
            && allow(ant3_memory::TOOL_NAME);

        let mut history_guidance = None;
        if memory_read || history_enabled {
            let mem_host = Arc::new(PlatformMemoryToolHost {
                store: self.clone(),
            });
            if memory_read {
                allowed_tools.insert(ant3_memory::TOOL_SEARCH.into());
                if allow(ant3_memory::TOOL_READ) {
                    allowed_tools.insert(ant3_memory::TOOL_READ.into());
                }
                if self
                    .contribution_active("tool", ant3_memory::TOOL_SAVE)
                    .unwrap_or(false)
                    && allow(ant3_memory::TOOL_SAVE)
                {
                    allowed_tools.insert(ant3_memory::TOOL_SAVE.into());
                }
            }
            if history_enabled {
                allowed_tools.insert(ant3_memory::TOOL_NAME.into());
            }
            let text = ant3_memory::guidance(history_enabled);
            if !request.external {
                guidance.push_str(&text);
            }
            history_guidance = Some(text);
            let history_opt =
                history_enabled.then_some(history_adapter as Arc<dyn LookupHost>);
            plugins.push(Arc::new(ant3_memory::plugin(
                mem_host,
                history_opt,
                run,
                request.mode,
            )));
        }

        Ok(ContextPluginBundle {
            plugins,
            allowed_tools,
            guidance,
            has_folders,
            has_history: history_enabled,
            history_guidance,
        })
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
