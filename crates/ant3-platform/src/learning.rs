//! Private device memory adapter backed by the ant3-memory plugin policy.
use crate::plugin_fault::plugin_fault;
use crate::store::Store;
use ant3_plugin_api::Result as PluginResult;
use ant3_plugin_api::learning::Evidence;
use ant3_storage::error::PResult;
use ant3_storage::now;
use serde_json::Value;

pub(crate) struct MemoryStorage<'a> {
    pub(crate) store: &'a Store,
}

fn to_plugin<T>(result: PResult<T>) -> PluginResult<T> {
    result.map_err(|error| error.1)
}

fn document(
    row: ant3_storage::repositories::colony_environment::MemoryDocumentRecord,
) -> ant3_memory::MemoryDocument {
    ant3_memory::MemoryDocument {
        id: row.id,
        name: row.name,
        text: row.text,
        revision: row.revision,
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

    fn private_records(&self, at: i64) -> PluginResult<Vec<ant3_memory::PrivateMemoryRecord>> {
        Ok(to_plugin(self.store.database().private_memory(at))?
            .into_iter()
            .map(|row| ant3_memory::PrivateMemoryRecord {
                kind: row.kind,
                scope: row.scope,
                name: row.name,
                text: row.text,
                source_run: row.source_run,
                evidence: row.evidence,
                observed_at: row.observed_at,
                corrected: row.corrected,
                confirmations: row.confirmations,
            })
            .collect())
    }

    fn save_private(&self, rows: &[ant3_memory::PrivateMemoryWrite]) -> PluginResult<usize> {
        let rows = rows
            .iter()
            .map(
                |row| ant3_storage::repositories::knowledge::PrivateMemoryWrite {
                    id: row.id.clone(),
                    kind: row.kind.clone(),
                    scope: row.scope.clone(),
                    name: row.name.clone(),
                    text: row.text.clone(),
                    source_run: row.source_run.clone(),
                    evidence: row.evidence.clone(),
                    observed_at: row.observed_at,
                    expires_at: row.expires_at,
                },
            )
            .collect::<Vec<_>>();
        to_plugin(self.store.database().save_private_memories(&rows, now()))
    }

    fn manual_documents(&self) -> PluginResult<Vec<ant3_memory::MemoryDocument>> {
        Ok(to_plugin(self.store.database().manual_memory_documents())?
            .into_iter()
            .map(document)
            .collect())
    }

    fn documents(&self, at: i64) -> PluginResult<Vec<ant3_memory::MemoryDocument>> {
        Ok(to_plugin(self.store.database().memory_documents(at))?
            .into_iter()
            .map(document)
            .collect())
    }

    fn write_document(
        &self,
        write: ant3_memory::DocumentWrite<'_>,
    ) -> PluginResult<Vec<ant3_memory::MemoryDocument>> {
        Ok(to_plugin(self.store.database().write_memory_document(
            write.id,
            write.name,
            write.text,
            write.revision,
            write.legacy,
            write.max_documents,
            write.total_bytes,
            write.at,
        ))?
        .into_iter()
        .map(document)
        .collect())
    }

    fn remove_document(
        &self,
        id: &str,
        revision: i64,
        at: i64,
    ) -> PluginResult<Vec<ant3_memory::MemoryDocument>> {
        Ok(to_plugin(
            self.store
                .database()
                .remove_memory_document(id, revision, at),
        )?
        .into_iter()
        .map(document)
        .collect())
    }

    fn legacy_memory(&self, id: &str) -> PluginResult<Option<String>> {
        to_plugin(self.store.database().legacy_memory(id))
    }
}

impl Store {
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

    pub fn recall_private(&self, request: &str) -> PResult<Vec<Value>> {
        if !self.contribution_active("action", "memory.recall")? {
            return Ok(Vec::new());
        }
        ant3_memory::recall_private(&MemoryStorage { store: self }, request, now())
            .map_err(plugin_fault)
    }

    pub(crate) fn memory_documents(&self, at: i64) -> PResult<Vec<ant3_memory::MemoryDocument>> {
        ant3_memory::documents(&MemoryStorage { store: self }, at).map_err(plugin_fault)
    }
}
