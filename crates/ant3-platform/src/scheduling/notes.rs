//! Root blackboard with evidence-backed conflict adjudication.
//!
//! CAS writes: matching expected_revision appends a new active revision.
//! Stale writes are adjudicated by trace-backed support instead of failing:
//! stronger evidence supersedes the incumbent; weaker or tied claims are
//! recorded as superseded history. Every adjudication is an auditable event.
use crate::store::Store;
use ant3_storage::error::{PResult, fault};
use ant3_storage::now;
use serde_json::{Value, json};

pub use crate::core_host::algorithms::notes::{Adjudication, adjudicate};
pub use crate::core_host::notes::{NOTE_WRITES_PER_RUN, NOTES_PER_ROOT, NoteInput};

fn support_score(
    database: &ant3_storage::Database,
    root: &str,
    support: &[String],
) -> PResult<f64> {
    let mut total = 0.0;
    for key in support {
        if let Some(trace) = database.trace_view(root, key)? {
            total += trace.1;
        }
    }
    Ok(crate::core_host::algorithms::traces::quantize_strength(
        total,
    ))
}

impl Store {
    /// Agent write with CAS + adjudication. Idempotent per command key.
    pub fn write_board_note(&self, run: &str, input: &NoteInput, key: &str) -> PResult<Value> {
        input.validate().map_err(|error| fault(400, &error.code))?;
        if key.is_empty() || key.len() > ant3_plugin_api::identity::COMMAND_KEY_BYTES {
            return Err(fault(400, "invalid_command_key"));
        }
        let root = self.database().active_board_scope(run)?["root_id"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        let command_scope = format!("note:{run}");
        let fingerprint = serde_json::to_string(input)?;
        let sources = self.resolve_source_refs(run, &input.source_refs)?;
        let mut body = input.body.clone();
        for url in &sources {
            if !body.contains(url.as_str()) {
                body.push_str("\n\n");
                body.push_str(url);
            }
        }
        if body.len() > crate::core_host::limits::BOARD_NOTE_BYTES {
            return Err(fault(400, "invalid_board_note"));
        }
        for trace in &input.support {
            if self.database().trace_view(&root, trace)?.is_none() {
                return Err(fault(400, "invalid_trace_reference"));
            }
        }
        let score = support_score(self.database(), &root, &input.support)?;
        let incumbent = self.database().active_note(&root, &input.key)?;
        let (
            expected_active_revision,
            expected_status,
            revision,
            status,
            superseded_by,
            event_kind,
            event_body,
            response,
        ) = match &incumbent {
            None => {
                if input.expected_revision != 0 {
                    return Err(fault(409, "note_revision_conflict"));
                }
                let response = json!({"key":input.key,"revision":1,"status":"active","adjudication":"created","support_score":score});
                (
                    None,
                    None,
                    1,
                    "active",
                    None,
                    "board.note_published",
                    json!({"key":input.key,"revision":1,"support_score":score,"source_run_id":run}),
                    response,
                )
            }
            Some(inc) => {
                let inc_rev = inc["revision"].as_i64().unwrap();
                let max_rev = self.database().max_note_revision(&root, &input.key)?;
                if input.expected_revision == inc_rev && inc["status"] == "active" {
                    let revision = max_rev + 1;
                    let response = json!({"key":input.key,"revision":revision,"status":"active","adjudication":"cas_update","support_score":score});
                    (
                        Some(inc_rev),
                        Some("active"),
                        revision,
                        "active",
                        None,
                        "board.note_published",
                        json!({"key":input.key,"revision":revision,"support_score":score,"source_run_id":run}),
                        response,
                    )
                } else {
                    let inc_support: Vec<String> = serde_json::from_value(inc["support"].clone())?;
                    let inc_score = support_score(self.database(), &root, &inc_support)?;
                    let verdict = adjudicate(inc_score, score);
                    let revision = max_rev + 1;
                    match verdict {
                        Adjudication::Supersede => {
                            let response = json!({"key":input.key,"revision":revision,"status":"active","adjudication":"superseded_incumbent","support_score":score});
                            (
                                Some(inc_rev),
                                Some("active"),
                                revision,
                                "active",
                                None,
                                "board.note_adjudicated",
                                json!({"key":input.key,"winner_revision":revision,"loser_revision":inc_rev,"winner_score":score,"loser_score":inc["support_score"],"rule":"stronger_evidence","source_run_id":run}),
                                response,
                            )
                        }
                        Adjudication::Keep | Adjudication::TieKeep => {
                            let rule = if verdict == Adjudication::TieKeep {
                                "tie_first_writer_wins"
                            } else {
                                "stronger_evidence"
                            };
                            let response = json!({"key":input.key,"revision":revision,"status":"superseded","adjudication":"incumbent_kept","support_score":score,"active_revision":inc_rev});
                            (
                                Some(inc_rev),
                                Some("active"),
                                revision,
                                "superseded",
                                Some(inc_rev),
                                "board.note_adjudicated",
                                json!({"key":input.key,"winner_revision":inc_rev,"loser_revision":revision,"winner_score":inc_score,"loser_score":score,"rule":rule,"source_run_id":run}),
                                response,
                            )
                        }
                    }
                }
            }
        };
        let response = self.database().write_note_command(
            &command_scope,
            key,
            &fingerprint,
            &root,
            &input.key,
            &body,
            &serde_json::to_string(&input.support)?,
            run,
            score,
            expected_active_revision,
            expected_status,
            revision,
            status,
            superseded_by,
            event_kind,
            &event_body,
            &response,
            NOTE_WRITES_PER_RUN,
            NOTES_PER_ROOT,
            now(),
        )?;
        self.database().workshop_signal(
            &root,
            run,
            if !matches!(response["adjudication"].as_str(), Some("created"|"cas_update")) { "conflict" } else { "note" },
            &json!({"key":input.key,"revision":response["revision"],"status":response["status"],"excerpt":body.chars().take(320).collect::<String>()}),
            now(),
        )?;
        let mut response = response;
        if !sources.is_empty() { response["sources"] = json!(sources); }
        Ok(response)
    }
    /// Resolve all selected revisions in a single snapshot. Only the run's
    /// root is visible. Never interpret nested references in a peer's text.
    pub fn compose_sections(&self, run: &str, sections: &Value) -> PResult<String> {
        let parts = sections
            .as_array()
            .filter(|p| (1..=64).contains(&p.len()))
            .ok_or_else(|| fault(400, "invalid_document_sections"))?;
        let scope = self.database().active_board_scope(run)?;
        let root = scope["root_id"].as_str().unwrap();
        let mut text = String::new();
        let mut selected = std::collections::HashSet::new();
        for (index, part) in parts.iter().enumerate() {
            if index > 0 {
                text.push_str("\n\n");
            }
            if let Some(literal) = part.as_str() {
                text.push_str(literal);
            } else {
                let key = part["key"]
                    .as_str()
                    .filter(|k| {
                        !k.is_empty() && k.len() <= ant3_plugin_api::identity::IDENTIFIER_BYTES
                    })
                    .ok_or_else(|| fault(400, "invalid_document_sections"))?;
                if !selected.insert(key)
                    || part.as_object().unwrap().len() != 2
                    || !part["revision"].is_u64()
                {
                    return Err(fault(400, "invalid_document_sections"));
                }
                let note = self
                    .database()
                    .active_note(root, key)?
                    .filter(|n| n["revision"] == part["revision"])
                    .ok_or_else(|| fault(409, "section_revision_changed"))?;
                text.push_str(note["body"].as_str().unwrap());
            }
            if text.len() > ant3_plugin_api::workspace::WORKSPACE_TEXT_BYTES {
                return Err(fault(400, "workspace_file_too_large"));
            }
        }
        if selected.is_empty() {
            return Err(fault(400, "invalid_document_sections"));
        }
        Ok(text)
    }

    /// Agent read: active notes plus recent superseded history per key.
    pub fn read_board_notes(&self, run: &str) -> PResult<Value> {
        let root = self.database().active_board_scope(run)?["root_id"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        Ok(
            json!({"root_id":root,"notes":self.database().board_notes(&root)?,"untrusted_evidence":true}),
        )
    }
    /// Operator view.
    pub fn board_notes(&self, root: &str) -> PResult<Value> {
        Ok(
            json!({"root_id":root,"notes":self.database().board_notes(root)?,"untrusted_evidence":true}),
        )
    }
}
