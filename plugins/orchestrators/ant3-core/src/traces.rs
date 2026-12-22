//! Pheromone-style trace dynamics for the shared task board.
//!
//! Traces are the stigmergy medium: verified events and bounded agent signals
//! reinforce them, and strength evaporates with a fixed half-life. Decay is
//! computed lazily at read/deposit time, so no background job is required.
use ant3_plugin_api::{
    error::{PResult, fault},
    identity::valid_name,
};
use serde::{Deserialize, Serialize};

pub use crate::limits::BOARD_TRACES_PER_ROOT as TRACES_PER_ROOT;
pub use crate::limits::BOARD_TRACES_PER_RUN as TRACE_DEPOSITS_PER_RUN;
/// Strength halves every 30 minutes without reinforcement.
pub use crate::limits::TRACE_HALF_LIFE_MS;
/// Saturation cap: positive feedback cannot grow without bound.
pub use crate::limits::TRACE_MAX_STRENGTH;
/// Local perception: agent trace reads default to trails at or above this
/// decayed strength. Weaker trails exist but stay below the agent's notice
/// threshold unless it explicitly asks for everything.
pub use crate::limits::TRACE_PERCEPTION_THRESHOLD as PERCEPTION_THRESHOLD;
/// Kinds an Agent may deposit. Quality-like kinds (`reuse`, `completion`,
/// `accepted`) are platform-only and tied to tool receipts or human review.
pub const AGENT_TRACE_KINDS: [&str; 3] = ["finding", "path", "blocker"];

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TraceInput {
    pub key: String,
    pub kind: String,
    #[serde(default)]
    pub note: String,
}
impl TraceInput {
    pub fn validate(&self) -> PResult<()> {
        if !valid_name(&self.key)
            || !AGENT_TRACE_KINDS.contains(&self.kind.as_str())
            || self.note.len() > crate::limits::BOARD_TRACE_NOTE_BYTES
        {
            return Err(fault(400, "invalid_board_trace"));
        }
        Ok(())
    }
}
