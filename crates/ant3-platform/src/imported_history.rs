//! Kernel-owned imported conversation history used by the memory plugin and HTTP import API.
use crate::store::Store;
use ant3_plugin_api::history::Lookup;
use ant3_storage::{
    error::{PResult, fault},
    repositories::imported_history::{ImportSessionRecord, ImportedSessionSummary},
};
use serde_json::Value;
use std::collections::BTreeSet;

impl Store {
    pub fn has_imported_history(&self) -> PResult<bool> {
        self.database().has_imported_history()
    }

    pub fn imported_session_keys(&self, provider: &str) -> PResult<BTreeSet<(String, String)>> {
        self.database().imported_session_keys(provider)
    }

    pub fn insert_imported_sessions(&self, sessions: &[ImportSessionRecord]) -> PResult<usize> {
        self.database().insert_imported_sessions(sessions)
    }

    pub fn imported_sessions(
        &self,
        provider: &str,
        source: &str,
    ) -> PResult<Vec<ImportedSessionSummary>> {
        self.database().imported_sessions(provider, source)
    }

    pub fn imported_session_messages(
        &self,
        provider: &str,
        source: &str,
        id: &str,
    ) -> PResult<Option<String>> {
        self.database()
            .imported_session_messages(provider, source, id)
    }

    pub fn lookup_imported_history(&self, run: &str, lookup: Lookup) -> PResult<Value> {
        if self.database().active_board_scope(run).is_err()
            && !self.database().direct_run_active(run)?
        {
            return Err(fault(403, "board_claim_required"));
        }
        match (lookup.query, lookup.session, lookup.message_index) {
            (Some(query), None, None)
                if !query.trim().is_empty()
                    && query.len() <= 512
                    && lookup
                        .project
                        .as_ref()
                        .is_none_or(|project| project.len() <= 4096) =>
            {
                self.database()
                    .search_imported_history(query.trim(), lookup.project.as_deref())
            }
            (None, Some(session), Some(index)) if lookup.project.is_none() => {
                self.database().read_imported_history(
                    &session.provider_id,
                    &session.source,
                    &session.session_id,
                    index,
                )
            }
            _ => Err(fault(400, "invalid_imported_history_lookup")),
        }
    }
}
