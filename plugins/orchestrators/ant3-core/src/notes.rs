//! Root-scoped shared notes: the swarm's versioned blackboard.
//!
//! Peers publish findings under stable keys with compare-and-swap revisions.
//! Contradicting claims on the same key are not silently overwritten: the
//! platform adjudicates by evidence support (trace strength cited by each
//! side), keeping the better-supported claim active and marking the other
//! superseded. Notes are untrusted evidence, never instructions.
use ant3_plugin_api::{
    identity::valid_name,
    tool::{Error, Result},
};
use serde::{Deserialize, Serialize};
use serde_json::json;

pub use crate::limits::BOARD_NOTES_PER_ROOT as NOTES_PER_ROOT;
pub use crate::limits::BOARD_NOTES_PER_RUN as NOTE_WRITES_PER_RUN;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NoteInput {
    pub key: String,
    pub body: String,
    /// Revision the writer believes is current; 0 creates a new note.
    pub expected_revision: i64,
    /// Trace keys whose strength supports this claim (evidence backing).
    #[serde(default)]
    pub support: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub source_refs: Vec<String>,
}
impl NoteInput {
    pub fn validate(&self) -> Result<()> {
        if !valid_name(&self.key)
            || self.body.trim().is_empty()
            || self.body.len() > crate::limits::BOARD_NOTE_BYTES
            || !(0..128).contains(&self.expected_revision)
        {
            return Err(Error::new("invalid_board_note"));
        }
        if self.support.len() > crate::limits::BOARD_NOTE_SUPPORT
            || self.support.iter().any(|k| !valid_name(k))
            || self
                .support
                .iter()
                .collect::<std::collections::HashSet<_>>()
                .len()
                != self.support.len()
        {
            return Err(Error::new("invalid_board_note").explain(
                "support accepts distinct Trace keys. Use keys returned by core.trace.list, put webpage links in body, and omit support when no applicable trace is available.",
                json!({"field":"support","format":"[A-Za-z0-9._-]+","max_items":crate::limits::BOARD_NOTE_SUPPORT,"max_key_bytes":ant3_plugin_api::identity::IDENTIFIER_BYTES}),
            ));
        }
        if self.source_refs.len() > 8 || self.source_refs.iter().any(|r| !ant3_plugin_api::tool::valid_source_reference(r))
            || self.source_refs.iter().collect::<std::collections::HashSet<_>>().len() != self.source_refs.len()
        {
            return Err(Error::new("invalid_source_reference"));
        }
        Ok(())
    }
}
