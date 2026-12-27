//! Storage adapter for the ant3-knowledge plugin policy and search index.
use crate::plugin_fault::plugin_fault;
use crate::store::Store;
use ant3_plugin_api::Result as PluginResult;
use ant3_storage::error::PResult;
use ant3_storage::now;
use serde_json::Value;

pub use ant3_knowledge::{Change, Item, MemoryEntry, State, schema, tokens, valid};

pub(crate) struct KnowledgeStorage<'a> {
    pub(crate) store: &'a Store,
}

fn to_plugin<T>(result: PResult<T>) -> PluginResult<T> {
    result.map_err(|error| error.1)
}

impl ant3_knowledge::KnowledgeHost for KnowledgeStorage<'_> {
    fn settings(&self) -> PluginResult<ant3_knowledge::Settings> {
        let defaults = ant3_knowledge::Settings::default();
        let owner = self
            .store
            .contribution_owner("action", "knowledge.recall")
            .map_err(|error| error.1)?
            .ok_or_else(|| "plugin_manifest_missing".to_owned())?;
        let number = |key: &str, default: usize| -> PluginResult<usize> {
            let value = self
                .store
                .plugin_setting_i64(&owner, "knowledge.search", key)
                .map_err(|error| error.1)?;
            Ok(value.map(|value| value.max(0) as usize).unwrap_or(default))
        };
        Ok(ant3_knowledge::Settings {
            recall_max_items: number("recall_max_items", defaults.recall_max_items)?,
            recall_max_bytes: number("recall_max_bytes", defaults.recall_max_bytes)?,
            search_page_size: number("search_page_size", defaults.search_page_size)?,
        })
    }

    fn has_knowledge(&self) -> PluginResult<bool> {
        to_plugin(self.store.database().knowledge_exists())
    }

    fn knowledge_body(&self, id: &str) -> PluginResult<Option<Option<String>>> {
        to_plugin(self.store.database().knowledge_body_by_id(id))
    }

    fn save_knowledge(&self, write: ant3_knowledge::KnowledgeWrite) -> PluginResult<()> {
        to_plugin(self.store.database().save_knowledge(
            ant3_storage::repositories::knowledge::KnowledgeWrite {
                id: write.id,
                expected_revision: write.expected_revision,
                revision: write.revision,
                updated_at: write.updated_at,
                body: write.body,
                topic: write.topic,
                aspect: write.aspect,
                content: write.content,
            },
        ))
    }

    fn forget_knowledge(&self, id: &str, expected_revision: i64, at: i64) -> PluginResult<()> {
        to_plugin(
            self.store
                .database()
                .forget_knowledge(id, expected_revision, at),
        )
    }

    fn knowledge_bodies(&self, limit: usize, offset: usize) -> PluginResult<Vec<String>> {
        to_plugin(self.store.database().knowledge_list_bodies(limit, offset))
    }

    fn ranked_bodies(&self, expression: &str) -> PluginResult<Vec<String>> {
        to_plugin(self.store.database().knowledge_ranked_bodies(expression))
    }

    fn live_workshop_facts(&self, since: i64) -> PluginResult<Vec<(String, String)>> {
        to_plugin(self.store.database().live_workshop_facts(since))
    }

    fn task_title(&self, task: &str) -> PluginResult<String> {
        to_plugin(self.store.database().knowledge_task_title(task))
    }

    fn audit_evidence(&self, audit: &str) -> PluginResult<String> {
        to_plugin(self.store.database().audit_evidence(audit))
    }

    fn source_counts(&self, run: &str) -> PluginResult<Value> {
        to_plugin(self.store.database().knowledge_source_counts(run))
    }

    fn record_knowledge_write(&self, audit: &str, counts: Value) -> PluginResult<()> {
        to_plugin(
            self.store
                .database()
                .append_event("knowledge.write", audit, counts),
        )
    }

    fn environment_search(&self, search: ant3_knowledge::EnvironmentSearch) -> PluginResult<Value> {
        let extensions = serde_json::to_string(&search.extensions)
            .map_err(|_| "stored_data_invalid".to_owned())?;
        to_plugin(self.store.database().colony_search(
            search.folder_id.as_deref(),
            &search.query,
            search.kind.as_deref(),
            search.modified_since,
            search.modified_before,
            &extensions,
            search.count_only,
            search.page_size,
            search.offset,
        ))
    }
}

impl Store {
    pub fn colony_memory_entries(&self, q: &str, offset: usize) -> PResult<Vec<MemoryEntry>> {
        self.require_contribution_active("action", "knowledge.read")?;
        ant3_knowledge::colony_memory_entries(&KnowledgeStorage { store: self }, q, offset, now())
            .map_err(plugin_fault)
    }

    pub fn knowledge(&self, q: &str, offset: usize) -> PResult<Vec<Item>> {
        self.require_contribution_active("action", "knowledge.read")?;
        ant3_knowledge::knowledge(&KnowledgeStorage { store: self }, q, offset, now())
            .map_err(plugin_fault)
    }

    pub fn recall_knowledge(&self, q: &str) -> PResult<Vec<Value>> {
        if !self.contribution_active("action", "knowledge.recall")? {
            return Ok(Vec::new());
        }
        ant3_knowledge::recall_knowledge(&KnowledgeStorage { store: self }, q, now())
            .map_err(plugin_fault)
    }

    /// Authorization may change while a previously received snapshot is live.
    /// Never treat omission by the prompt budget as evidence of agreement.
    pub fn merge_workshop_recall(&self, query: &str, items: &mut Vec<Value>) -> PResult<()> {
        if !self.contribution_active("action", "knowledge.recall")? {
            return Ok(());
        }
        ant3_knowledge::merge_workshop_recall(
            &KnowledgeStorage { store: self },
            query,
            items,
            now(),
        )
        .map_err(plugin_fault)
    }

    pub fn recall_workshop(&self, query: &str) -> PResult<Vec<Value>> {
        let mut items = Vec::new();
        self.merge_workshop_recall(query, &mut items)?;
        Ok(items)
    }

    pub fn change_knowledge(&self, id: &str, change: Change) -> PResult<()> {
        self.require_contribution_active("action", "knowledge.write")?;
        ant3_knowledge::change_knowledge(&KnowledgeStorage { store: self }, id, change, now())
            .map_err(plugin_fault)
    }

    pub(crate) fn harvest_knowledge(&self, job: &Value) -> PResult<()> {
        if !self.contribution_active("action", "knowledge.harvest")? {
            return Ok(());
        }
        ant3_knowledge::harvest::settled(&KnowledgeStorage { store: self }, job, now())
            .map_err(plugin_fault)
    }
}
