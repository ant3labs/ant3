//! Root blackboard with evidence-backed conflict adjudication.
//!
//! CAS writes: matching expected_revision appends a new active revision.
//! Stale writes are adjudicated by trace-backed support instead of failing:
//! stronger evidence supersedes the incumbent; weaker or tied claims are
//! recorded as superseded history. Every adjudication is an auditable event.
use ant3_storage::error::{PResult, fault};
use ant3_storage::now;
use crate::{
    board::{active_scope, receipt, replay},
    store::{Store, event},
};
use rusqlite::Transaction;
use serde_json::{Value, json};

pub use ant3_core::notes::{NOTE_WRITES_PER_RUN, NOTES_PER_ROOT, NoteInput};
pub use ant3_core::algorithms::notes::{Adjudication, adjudicate};

fn support_score(tx: &Transaction<'_>, root: &str, support: &[String]) -> PResult<f64> {
    let mut total = 0.0;
    for key in support {
        if let Some(trace) = crate::traces::trace_view(tx, root, key)? {
            total += trace["strength"].as_f64().unwrap_or(0.0);
        }
    }
    Ok(ant3_core::algorithms::traces::quantize_strength(total))
}

fn current(tx: &Transaction<'_>, root: &str, key: &str) -> PResult<Option<Value>> {
    ant3_storage::repositories::notes::active_note_tx(tx, root, key)
}

struct NoteRow<'a> {
    root: &'a str,
    input: &'a NoteInput,
    revision: i64,
    status: &'a str,
    score: f64,
    run: &'a str,
    superseded_by: Option<i64>,
}
fn insert(tx: &Transaction<'_>, row: NoteRow<'_>) -> PResult<()> {
    ant3_storage::repositories::notes::insert_note_tx(
        tx, row.root, &row.input.key, row.revision, &row.input.body, row.status,
        &serde_json::to_string(&row.input.support)?, row.score, row.run,
        row.superseded_by, now(),
    )
}

impl Store {
    /// Agent write with CAS + adjudication. Idempotent per command key.
    pub fn write_board_note(&self, run: &str, input: &NoteInput, key: &str) -> PResult<Value> {
        input.validate()?;
        if key.is_empty() || key.len() > ant3_plugin_api::identity::COMMAND_KEY_BYTES {
            return Err(fault(400, "invalid_command_key"));
        }
        self.board_transaction(|tx| {
            let scope = active_scope(tx, run)?;
            let root = scope["root_id"].as_str().unwrap();
            let command_scope = format!("note:{run}");
            let fingerprint = serde_json::to_string(input)?;
            if let Some(value) = replay(tx, &command_scope, key, &fingerprint)? {
                return Ok(value);
            }
            let used = ant3_storage::repositories::commands::command_count_for_scope_tx(
                tx,
                &format!("board:{command_scope}"),
            )?;
            if used >= NOTE_WRITES_PER_RUN {
                return Err(fault(409, "board_note_quota"));
            }
            let score = support_score(tx, root, &input.support)?;
            let incumbent = current(tx, root, &input.key)?;
            let response = match &incumbent {
                None => {
                    if input.expected_revision != 0 {
                        return Err(fault(409, "note_revision_conflict"));
                    }
                    let count = ant3_storage::repositories::notes::note_key_count_tx(tx, root)?;
                    if count >= NOTES_PER_ROOT {
                        return Err(fault(409, "board_note_capacity"));
                    }
                    insert(tx, NoteRow { root, input, revision: 1, status: "active", score, run, superseded_by: None })?;
                    event(tx, "board.note_published", root, json!({"key":input.key,"revision":1,"support_score":score,"source_run_id":run}))?;
                    json!({"key":input.key,"revision":1,"status":"active","adjudication":"created","support_score":score})
                }
                Some(inc) => {
                    let inc_rev = inc["revision"].as_i64().unwrap();
                    // Revisions are monotonic per key even when losers are
                    // recorded above the active incumbent.
                    let max_rev = ant3_storage::repositories::notes::max_revision_tx(tx, root, &input.key)?;
                    if input.expected_revision == inc_rev && inc["status"] == "active" {
                        // Clean CAS update.
                        let revision = max_rev + 1;
                        insert(tx, NoteRow { root, input, revision, status: "active", score, run, superseded_by: None })?;
                        ant3_storage::repositories::notes::supersede_tx(tx, root, &input.key, inc_rev, revision)?;
                        event(tx, "board.note_published", root, json!({"key":input.key,"revision":revision,"support_score":score,"source_run_id":run}))?;
                        json!({"key":input.key,"revision":revision,"status":"active","adjudication":"cas_update","support_score":score})
                    } else {
                        // Conflict: adjudicate by evidence support. Both sides
                        // are evaporated to now so decay jitter cannot flip it.
                        let inc_support: Vec<String> = serde_json::from_value(inc["support"].clone())?;
                        let inc_score = support_score(tx, root, &inc_support)?;
                        let verdict = adjudicate(inc_score, score);
                        let revision = max_rev + 1;
                        match verdict {
                            Adjudication::Supersede => {
                                insert(tx, NoteRow { root, input, revision, status: "active", score, run, superseded_by: None })?;
                                ant3_storage::repositories::notes::supersede_tx(tx, root, &input.key, inc_rev, revision)?;
                                event(tx, "board.note_adjudicated", root, json!({"key":input.key,"winner_revision":revision,"loser_revision":inc_rev,"winner_score":score,"loser_score":inc["support_score"],"rule":"stronger_evidence","source_run_id":run}))?;
                                json!({"key":input.key,"revision":revision,"status":"active","adjudication":"superseded_incumbent","support_score":score})
                            }
                            Adjudication::Keep | Adjudication::TieKeep => {
                                insert(tx, NoteRow { root, input, revision, status: "superseded", score, run, superseded_by: Some(inc_rev) })?;
                                let rule = if verdict == Adjudication::TieKeep { "tie_first_writer_wins" } else { "stronger_evidence" };
                                event(tx, "board.note_adjudicated", root, json!({"key":input.key,"winner_revision":inc_rev,"loser_revision":revision,"winner_score":inc_score,"loser_score":score,"rule":rule,"source_run_id":run}))?;
                                json!({"key":input.key,"revision":revision,"status":"superseded","adjudication":"incumbent_kept","support_score":score,"active_revision":inc_rev})
                            }
                        }
                    }
                }
            };
            crate::board::workshop::signal(tx,root,run,if !matches!(response["adjudication"].as_str(),Some("created"|"cas_update")) {"conflict"} else {"note"},
                json!({"key":input.key,"revision":response["revision"],"status":response["status"],
                "excerpt":input.body.chars().take(320).collect::<String>()}))?;
            receipt(tx, &command_scope, key, &fingerprint, response)
        })
    }
    /// Resolve all selected revisions in a single snapshot. Only the run's
    /// root is visible. Never interpret nested references in a peer's text.
    pub fn compose_sections(&self, run: &str, sections: &Value) -> PResult<String> {
        let parts = sections.as_array().filter(|p| (1..=64).contains(&p.len()))
            .ok_or_else(|| fault(400,"invalid_document_sections"))?;
        self.board_transaction(|tx| {
            let scope = active_scope(tx,run)?;
            let root = scope["root_id"].as_str().unwrap();
            let mut text = String::new();
            let mut selected = std::collections::HashSet::new();
            for (index,part) in parts.iter().enumerate() {
                if index>0 { text.push_str("\n\n"); }
                if let Some(literal) = part.as_str() {
                    text.push_str(literal);
                } else {
                    let key = part["key"].as_str().filter(|k| !k.is_empty() && k.len()<=ant3_plugin_api::identity::IDENTIFIER_BYTES)
                        .ok_or_else(|| fault(400,"invalid_document_sections"))?;
                    if !selected.insert(key) || part.as_object().unwrap().len()!=2 || !part["revision"].is_u64() {
                        return Err(fault(400,"invalid_document_sections"));
                    }
                    let note = current(tx,root,key)?.filter(|n| n["revision"]==part["revision"])
                        .ok_or_else(|| fault(409,"section_revision_changed"))?;
                    text.push_str(note["body"].as_str().unwrap());
                }
                if text.len()>ant3_plugin_api::workspace::WORKSPACE_TEXT_BYTES {return Err(fault(400,"workspace_file_too_large"));}
            }
            if selected.is_empty() {return Err(fault(400,"invalid_document_sections"));}
            Ok(text)
        })
    }

    /// Agent read: active notes plus recent superseded history per key.
    pub fn read_board_notes(&self, run: &str) -> PResult<Value> {
        self.board_transaction(|tx| {
            let scope = active_scope(tx, run)?;
            notes_in(tx, scope["root_id"].as_str().unwrap())
        })
    }
    /// Operator view.
    pub fn board_notes(&self, root: &str) -> PResult<Value> {
        self.board_transaction(|tx| {
            let exists = ant3_storage::repositories::notes::task_exists_tx(tx, root)?;
            if !exists {
                return Err(fault(404, "board_task_not_found"));
            }
            notes_in(tx, root)
        })
    }
}

fn notes_in(tx: &Transaction<'_>, root: &str) -> PResult<Value> {
    let notes = ant3_storage::repositories::notes::list_notes_tx(tx, root)?;
    Ok(json!({"root_id":root,"notes":notes,"untrusted_evidence":true}))
}
