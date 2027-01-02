//! Scoped memory adapter backed by the `ant3-memory` plugin policy.
use crate::plugin_fault::plugin_fault;
use crate::store::Store;
use ant3_plugin_api::Result as PluginResult;
use ant3_plugin_api::context::{
    ContextContribution, ContextContributor, MemorySaveInput, PreparedLearning, RecordOrigin,
    RecordScope, RunContextRequest, RunScopeMode,
};
use ant3_plugin_api::learning::Evidence;
use ant3_storage::error::PResult;
use ant3_storage::now;
use serde_json::Value;

pub use ant3_memory::{MemoryDocument, MemoryTitle, MemoryUpdate};

pub(crate) struct MemoryStorage<'a> {
    pub(crate) store: &'a Store,
}

fn to_plugin<T>(result: PResult<T>) -> PluginResult<T> {
    result.map_err(|error| error.1)
}

fn map_document(row: ant3_storage::repositories::memory::MemoryRecordRow) -> MemoryDocument {
    MemoryDocument {
        id: row.id,
        scope: RecordScope::parse(&row.scope).unwrap_or(RecordScope::Personal),
        origin: RecordOrigin::parse(&row.origin).unwrap_or(RecordOrigin::Manual),
        name: row.title,
        text: row.text,
        revision: row.revision,
        updated_at: row.updated_at,
    }
}

fn map_title(row: ant3_storage::repositories::memory::MemoryTitleRow) -> MemoryTitle {
    MemoryTitle {
        id: row.id,
        scope: RecordScope::parse(&row.scope).unwrap_or(RecordScope::Personal),
        origin: RecordOrigin::parse(&row.origin).unwrap_or(RecordOrigin::Manual),
        title: row.title,
        updated_at: row.updated_at,
    }
}

impl ant3_memory::MemoryStore for MemoryStorage<'_> {
    fn settings(&self) -> PluginResult<ant3_memory::Settings> {
        let defaults = ant3_memory::Settings::default();
        let owner = self
            .store
            .contribution_owner("action", "memory.recall")
            .map_err(|error| error.1)?
            .ok_or_else(|| "plugin_manifest_missing".to_owned())?;
        let number = |key: &str, default: usize| -> PluginResult<usize> {
            let value = self
                .store
                .plugin_setting_i64(&owner, "memory.recall", key)
                .map_err(|error| error.1)?;
            Ok(value.map(|value| value.max(0) as usize).unwrap_or(default))
        };
        let learning = self
            .store
            .plugin_setting_value(&owner, "memory.recall", "learning_enabled")
            .map_err(|error| error.1)?
            .and_then(|value| value.as_bool())
            .unwrap_or(defaults.learning_enabled);
        Ok(ant3_memory::Settings {
            recall_max_items: number("recall_max_items", defaults.recall_max_items)?,
            recall_max_bytes: number("recall_max_bytes", defaults.recall_max_bytes)?,
            learning_enabled: learning,
        })
    }

    fn recent_requests(&self, run: &str) -> PluginResult<Vec<String>> {
        to_plugin(self.store.database().learning_requests(run))
    }

    fn list_memories(
        &self,
        scopes: &[RecordScope],
        query: Option<&str>,
        at: i64,
        limit: usize,
        offset: usize,
    ) -> PluginResult<Vec<MemoryDocument>> {
        let scope_strs: Vec<&str> = scopes.iter().map(|s| s.as_str()).collect();
        Ok(to_plugin(
            self.store
                .database()
                .list_memories(&scope_strs, query, at, limit, offset),
        )?
        .into_iter()
        .map(map_document)
        .collect())
    }

    fn list_titles(
        &self,
        scopes: &[RecordScope],
        at: i64,
        limit: usize,
    ) -> PluginResult<Vec<MemoryTitle>> {
        let scope_strs: Vec<&str> = scopes.iter().map(|s| s.as_str()).collect();
        Ok(
            to_plugin(self.store.database().list_memory_titles(&scope_strs, at, limit))?
                .into_iter()
                .map(map_title)
                .collect(),
        )
    }

    fn get_memory(&self, id: &str, at: i64) -> PluginResult<Option<MemoryDocument>> {
        Ok(to_plugin(self.store.database().get_memory(id, at))?.map(map_document))
    }

    fn get_memory_by_title(
        &self,
        scope: RecordScope,
        title: &str,
        at: i64,
    ) -> PluginResult<Option<MemoryDocument>> {
        Ok(to_plugin(
            self.store
                .database()
                .get_memory_by_title(scope.as_str(), title, at),
        )?
        .map(map_document))
    }

    fn upsert_memory(
        &self,
        write: ant3_memory::MemoryWrite<'_>,
        max_documents: usize,
        total_bytes: usize,
    ) -> PluginResult<MemoryDocument> {
        let row = to_plugin(self.store.database().upsert_memory(
            &ant3_storage::repositories::memory::MemoryUpsert {
                id: write.id.to_owned(),
                scope: write.scope.as_str().to_owned(),
                origin: write.origin.as_str().to_owned(),
                kind: write.kind.to_owned(),
                topic_scope: write.topic_scope.to_owned(),
                title: write.title.to_owned(),
                text: write.text.to_owned(),
                source_run: write.source_run.map(str::to_owned),
                evidence: write.evidence.map(str::to_owned),
                expected_revision: write.expected_revision,
                expires_at: write.expires_at,
                at: write.at,
            },
            max_documents,
            total_bytes,
        ))?;
        Ok(map_document(row))
    }

    fn delete_memory(
        &self,
        id: &str,
        expected_revision: Option<i64>,
        at: i64,
    ) -> PluginResult<()> {
        to_plugin(
            self.store
                .database()
                .delete_memory(id, expected_revision, at),
        )
    }

    fn save_auto_memories(&self, rows: &[ant3_memory::AutoMemoryWrite], at: i64) -> PluginResult<usize> {
        let upserts: Vec<ant3_storage::repositories::memory::MemoryUpsert> = rows
            .iter()
            .map(|row| ant3_storage::repositories::memory::MemoryUpsert {
                id: row.id.clone(),
                scope: row.scope.as_str().to_owned(),
                origin: RecordOrigin::Auto.as_str().to_owned(),
                kind: row.kind.clone(),
                topic_scope: row.topic_scope.clone(),
                title: row.title.clone(),
                text: row.text.clone(),
                source_run: Some(row.source_run.clone()),
                evidence: Some(row.evidence.clone()),
                expected_revision: None,
                expires_at: Some(row.expires_at),
                at: row.at,
            })
            .collect();
        to_plugin(self.store.database().save_auto_memories(&upserts, at))
    }
}

pub(crate) struct MemoryContextContributor<'a> {
    pub(crate) store: &'a Store,
}

impl ContextContributor for MemoryContextContributor<'_> {
    fn id(&self) -> &str {
        ant3_memory::PLUGIN_ID
    }

    fn contribute(&self, request: &RunContextRequest) -> PluginResult<ContextContribution> {
        self.store
            .collect_memory_context(request.mode, &request.query)
            .map_err(|error| error.1)
    }
}

impl Store {
    pub fn list_memory_documents(
        &self,
        scope: RecordScope,
        query: Option<&str>,
        limit: usize,
        offset: usize,
    ) -> PResult<Vec<MemoryDocument>> {
        self.require_contribution_active("action", "memory.recall")?;
        ant3_memory::list_documents(&MemoryStorage { store: self }, scope, query, now(), limit, offset)
            .map_err(plugin_fault)
    }

    pub fn save_memory_document(
        &self,
        id: &str,
        input: MemoryUpdate,
    ) -> PResult<Vec<MemoryDocument>> {
        self.require_contribution_active("action", "memory.documents.write")?;
        ant3_memory::save_manual_document(&MemoryStorage { store: self }, id, input, now())
            .map_err(plugin_fault)
    }

    pub fn delete_memory_document(
        &self,
        id: &str,
        revision: i64,
        scope: Option<RecordScope>,
    ) -> PResult<Vec<MemoryDocument>> {
        self.require_contribution_active("action", "memory.documents.write")?;
        ant3_memory::delete_manual_document(
            &MemoryStorage { store: self },
            id,
            revision,
            scope,
            now(),
        )
        .map_err(plugin_fault)
    }

    pub(crate) fn collect_memory_context(
        &self,
        mode: RunScopeMode,
        query: &str,
    ) -> PResult<ContextContribution> {
        if !self.contribution_active("action", "memory.recall")? {
            return Ok(ContextContribution::default());
        }
        ant3_memory::build_context(&MemoryStorage { store: self }, mode, query, now())
            .map_err(plugin_fault)
    }

    pub fn search_memories_for_run(
        &self,
        run: &str,
        mode: RunScopeMode,
        query: &str,
        scope: Option<RecordScope>,
        limit: usize,
    ) -> PResult<Value> {
        self.authorize_colony_environment_run(run)?;
        self.require_contribution_active("action", "memory.recall")?;
        ant3_memory::search_for_run(
            &MemoryStorage { store: self },
            mode,
            query,
            scope,
            limit,
            now(),
        )
        .map_err(plugin_fault)
    }

    pub fn read_memory_for_run(
        &self,
        run: &str,
        mode: RunScopeMode,
        id: &str,
    ) -> PResult<Value> {
        self.authorize_colony_environment_run(run)?;
        self.require_contribution_active("action", "memory.recall")?;
        ant3_memory::read_for_run(&MemoryStorage { store: self }, mode, id, now())
            .map_err(plugin_fault)
    }

    pub fn save_memory_for_run(
        &self,
        run: &str,
        mode: RunScopeMode,
        input: MemorySaveInput<'_>,
    ) -> PResult<Value> {
        self.authorize_colony_environment_run(run)?;
        self.require_contribution_active("action", "memory.documents.write")?;
        ant3_memory::save_for_run(&MemoryStorage { store: self }, run, mode, input, now())
            .map_err(plugin_fault)
    }

    pub fn prepare_memory_learning(
        &self,
        run: &str,
        request: &str,
        report: &Value,
    ) -> PResult<Option<PreparedLearning>> {
        if !self.contribution_active("action", "memory.learn")? {
            return Ok(None);
        }
        let storage = MemoryStorage { store: self };
        if !ant3_memory::learning_enabled(&storage).map_err(plugin_fault)? {
            return Ok(None);
        }
        // Skip background extraction when the run already saved memories explicitly via `memory.save`.
        if ant3_memory::run_saved_memory(report) {
            return Ok(None);
        }
        // Skip pure casual chat turns with no substantive tool execution receipts.
        // Everyday personal facts are captured proactively via `memory.save` during the main turn.
        let mut evidence = ant3_memory::collect_evidence(Vec::new(), report);
        if evidence.receipts.is_empty() {
            return Ok(None);
        }
        let recent_context =
            ant3_memory::learning_recent_context(&storage, run).map_err(plugin_fault)?;
        let clipped_request = ant3_memory::clip_request(request);
        let current_user = format!("User: {clipped_request}");
        let mut all_requests = recent_context.clone();
        all_requests.push(current_user);
        evidence.requests = all_requests;
        let keys = self.learning_prior_labels(&evidence.requests.join("\n"))?;
        let mut current_turn = serde_json::json!({
            "user": clipped_request,
        });
        if let Some(output) = report["output"]
            .as_str()
            .map(str::trim)
            .filter(|text| !text.is_empty())
        {
            let clipped: String = output.chars().take(300).collect();
            current_turn["assistant"] = serde_json::json!(clipped);
        }
        let input_json = serde_json::json!({
            "recent_context": recent_context,
            "current_turn": current_turn,
            "receipts": evidence.receipts,
            "prior_labels": keys,
            "success": evidence.successful,
        })
        .to_string();
        Ok(Some(PreparedLearning {
            system_prompt: ant3_memory::LEARNING_PROMPT.to_owned(),
            input_json,
            evidence,
        }))
    }

    pub fn learning_prior_labels(&self, query: &str) -> PResult<Vec<String>> {
        if !self.contribution_active("action", "memory.recall")? {
            return Ok(Vec::new());
        }
        let docs = ant3_memory::list_documents(
            &MemoryStorage { store: self },
            RecordScope::Personal,
            Some(query),
            now(),
            12,
            0,
        )
        .map_err(plugin_fault)?;
        Ok(docs.into_iter().map(|d| d.name).collect())
    }

    pub fn learning_requests(&self, run: &str, request: &str) -> PResult<Vec<String>> {
        if !self.contribution_active("action", "memory.learn")? {
            return Ok(Vec::new());
        }
        ant3_memory::learning_requests(&MemoryStorage { store: self }, run, request)
            .map_err(plugin_fault)
    }

    pub fn learn_private(
        &self,
        run: &str,
        at: i64,
        evidence: &Evidence,
        candidates: &[Value],
    ) -> PResult<usize> {
        if !self.contribution_active("action", "memory.learn")? {
            return Ok(0);
        }
        ant3_memory::learn_private(
            &MemoryStorage { store: self },
            run,
            at,
            evidence,
            candidates,
        )
        .map_err(plugin_fault)
    }
}
