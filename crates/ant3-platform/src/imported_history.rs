//! Read-only access to the desktop's opt-in conversation imports.
use crate::store::Store;
use ant3_plugin_api::history::Lookup;
use ant3_storage::error::{PResult, fault};
use serde_json::{Value, json};

impl Store {
    pub fn has_imported_history(&self) -> PResult<bool> {
        ant3_storage::repositories::imported_history::has(self.imported_history_path())
    }

    pub fn lookup_imported_history(&self, run: &str, lookup: Lookup) -> PResult<Value> {
        self.database().active_board_scope(run)?;
        match (lookup.query, lookup.session, lookup.message_index) {
            (Some(query), None, None)
                if !query.trim().is_empty()
                    && query.len() <= 512
                    && lookup
                        .project
                        .as_ref()
                        .is_none_or(|project| project.len() <= 4096) =>
            {
                ant3_storage::repositories::imported_history::search(
                    self.imported_history_path(),
                    query.trim(),
                    lookup.project.as_deref(),
                )
                .map(|value| value.unwrap_or_else(|| json!({"matches": []})))
            }
            (None, Some(session), Some(index)) if lookup.project.is_none() => {
                ant3_storage::repositories::imported_history::read(
                    self.imported_history_path(),
                    &session.provider_id,
                    &session.source,
                    &session.session_id,
                    index,
                )
                .map(|value| value.unwrap_or_else(|| json!({"messages": []})))
            }
            _ => Err(fault(400, "invalid_imported_history_lookup")),
        }
    }
}
