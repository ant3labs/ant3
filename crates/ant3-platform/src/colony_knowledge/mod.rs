//! Storage adapter for the `ant3-knowledge` plugin policy and FTS5 index.
use crate::plugin_fault::plugin_fault;
use crate::store::Store;
use ant3_plugin_api::Result as PluginResult;
use ant3_plugin_api::context::{
    ContextContribution, ContextContributor, KnowledgeSaveInput, RecordOrigin, RecordScope,
    RunContextRequest, RunScopeMode,
};
use ant3_plugin_api::environment::Search;
use ant3_storage::error::PResult;
use ant3_storage::now;
use serde_json::Value;

pub use ant3_knowledge::{Change, Item, State};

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

    fn has_knowledge(&self, scopes: &[RecordScope]) -> PluginResult<bool> {
        let strs: Vec<&str> = scopes.iter().map(|s| s.as_str()).collect();
        to_plugin(self.store.database().knowledge_exists(&strs))
    }

    fn knowledge_row(&self, id: &str) -> PluginResult<Option<ant3_knowledge::StoredKnowledgeRow>> {
        Ok(
            to_plugin(self.store.database().knowledge_row_by_id(id))?.map(|row| {
                ant3_knowledge::StoredKnowledgeRow {
                    scope: RecordScope::parse(&row.scope).unwrap_or(RecordScope::Colony),
                    origin: RecordOrigin::parse(&row.origin).unwrap_or(RecordOrigin::Manual),
                    revision: row.revision,
                    body: row.body,
                }
            }),
        )
    }

    fn knowledge_row_by_title(
        &self,
        scope: RecordScope,
        title: &str,
    ) -> PluginResult<Option<(String, ant3_knowledge::StoredKnowledgeRow)>> {
        Ok(
            to_plugin(
                self.store
                    .database()
                    .knowledge_row_by_title(scope.as_str(), title),
            )?
            .map(|(id, row)| {
                (
                    id,
                    ant3_knowledge::StoredKnowledgeRow {
                        scope: RecordScope::parse(&row.scope).unwrap_or(RecordScope::Colony),
                        origin: RecordOrigin::parse(&row.origin).unwrap_or(RecordOrigin::Manual),
                        revision: row.revision,
                        body: row.body,
                    },
                )
            }),
        )
    }

    fn save_knowledge(&self, write: ant3_knowledge::KnowledgeWrite) -> PluginResult<()> {
        to_plugin(self.store.database().save_knowledge(
            ant3_storage::repositories::knowledge::KnowledgeWrite {
                id: write.id,
                scope: write.scope.as_str().to_owned(),
                origin: write.origin.as_str().to_owned(),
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

    fn knowledge_rows(
        &self,
        scopes: &[RecordScope],
        limit: usize,
        offset: usize,
    ) -> PluginResult<Vec<(RecordScope, RecordOrigin, String)>> {
        let strs: Vec<&str> = scopes.iter().map(|s| s.as_str()).collect();
        Ok(
            to_plugin(self.store.database().knowledge_list_rows(&strs, limit, offset))?
                .into_iter()
                .map(|(scope, origin, body)| {
                    (
                        RecordScope::parse(&scope).unwrap_or(RecordScope::Colony),
                        RecordOrigin::parse(&origin).unwrap_or(RecordOrigin::Manual),
                        body,
                    )
                })
                .collect(),
        )
    }

    fn ranked_rows(
        &self,
        scopes: &[RecordScope],
        expression: &str,
        limit: usize,
    ) -> PluginResult<Vec<ant3_knowledge::RankedKnowledgeRow>> {
        let strs: Vec<&str> = scopes.iter().map(|s| s.as_str()).collect();
        Ok(to_plugin(
            self.store
                .database()
                .knowledge_ranked_rows(&strs, expression, limit),
        )?
        .into_iter()
        .map(|row| ant3_knowledge::RankedKnowledgeRow {
            scope: RecordScope::parse(&row.scope).unwrap_or(RecordScope::Colony),
            origin: RecordOrigin::parse(&row.origin).unwrap_or(RecordOrigin::Manual),
            body: row.body,
            score: row.score,
        })
        .collect())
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

pub(crate) struct KnowledgeContextContributor<'a> {
    pub(crate) store: &'a Store,
}

impl ContextContributor for KnowledgeContextContributor<'_> {
    fn id(&self) -> &str {
        ant3_knowledge::PLUGIN_ID
    }

    fn contribute(&self, request: &RunContextRequest) -> PluginResult<ContextContribution> {
        self.store
            .collect_knowledge_context(request.mode, &request.query)
            .map_err(|error| error.1)
    }
}

impl Store {
    pub fn list_knowledge_items(
        &self,
        scope: Option<RecordScope>,
        q: &str,
        offset: usize,
    ) -> PResult<Vec<Item>> {
        self.require_contribution_active("action", "knowledge.read")?;
        ant3_knowledge::list_items(&KnowledgeStorage { store: self }, scope, q, offset, now())
            .map_err(plugin_fault)
    }

    pub(crate) fn collect_knowledge_context(
        &self,
        mode: RunScopeMode,
        query: &str,
    ) -> PResult<ContextContribution> {
        if !self.contribution_active("action", "knowledge.recall")? {
            return Ok(ContextContribution::default());
        }
        ant3_knowledge::build_context(&KnowledgeStorage { store: self }, mode, query, now())
            .map_err(plugin_fault)
    }

    pub fn search_knowledge_for_run(
        &self,
        run: &str,
        mode: RunScopeMode,
        search: &Search,
    ) -> PResult<Value> {
        self.authorize_colony_environment_run(run)?;
        self.require_contribution_active("action", "knowledge.read")?;
        ant3_knowledge::search_for_run(
            &KnowledgeStorage { store: self },
            mode,
            search,
            now(),
        )
        .map_err(plugin_fault)
    }

    pub fn read_knowledge_for_run(
        &self,
        run: &str,
        mode: RunScopeMode,
        id: &str,
    ) -> PResult<Value> {
        self.authorize_colony_environment_run(run)?;
        self.require_contribution_active("action", "knowledge.read")?;
        ant3_knowledge::read_for_run(&KnowledgeStorage { store: self }, mode, id, now())
            .map_err(plugin_fault)
    }

    pub fn save_knowledge_for_run(
        &self,
        run: &str,
        mode: RunScopeMode,
        input: KnowledgeSaveInput<'_>,
    ) -> PResult<Value> {
        self.authorize_colony_environment_run(run)?;
        self.require_contribution_active("action", "knowledge.write")?;
        ant3_knowledge::save_for_run(&KnowledgeStorage { store: self }, run, mode, input, now())
            .map_err(plugin_fault)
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
