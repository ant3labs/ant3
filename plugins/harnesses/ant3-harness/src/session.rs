//! Portable conversation checkpoints. Storage implementations must atomically
//! compare revisions; a stale writer must never overwrite another turn.
use crate::{
    Call, Error, ModelInput, Observation, Report, Result, ToolExecution, ToolOutput, ToolProgress,
    ToolReceipt, ToolSpec, Turn,
};
pub use ant3_plugin_api::harness::SessionCheckpoint;
use ant3_plugin_api::tool::ToolEffectPolicy;
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Mutex,
};

/// Shape of a durable checkpoint. A store that meets a newer value must refuse
/// it rather than guess at fields it does not know.
pub const FORMAT_VERSION: u32 = 6;

/// Immutable checkpoint delta. Its index is the stable event cursor. Replay
/// never invokes a model, tool, observer or transport.
#[derive(Clone, Serialize, Deserialize)]
pub struct SessionEvent {
    pub at_ms: u64,
    pub turns: Vec<Turn>,
    pub requests: Vec<RequestRecord>,
    pub dispatches: Vec<ToolDispatch>,
    pub inputs: BTreeMap<String, String>,
    pub completed: BTreeMap<String, Report>,
    pub active_run: Option<String>,
    pub active_delivery: Option<String>,
    pub active_start: usize,
    pub compaction: Option<Compaction>,
}

fn effectful_by_default() -> ToolEffectPolicy {
    ToolEffectPolicy::Effectful
}

#[derive(Clone, Serialize, Deserialize)]
pub struct ToolDispatch {
    pub run_id: String,
    pub original: Call,
    pub effective: Call,
    pub denied: Option<Error>,
    #[serde(default = "effectful_by_default")]
    pub effect_policy: ToolEffectPolicy,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolEffectResolution {
    Committed,
    NotStarted,
    Unknown,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Compaction {
    /// Exclusive raw-history boundary; original turns remain immutable.
    pub through: usize,
    pub summary: String,
    /// Number of summarized/trimmed generations applied to the session.
    #[serde(default)]
    pub generations: u32,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct RequestRecord {
    /// None for a normal reply; internal requests are also durable and replayable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub purpose: Option<String>,
    /// Present only when a policy rewrites the projected request.
    #[serde(default)]
    pub override_input: Option<ModelInput>,
    pub run_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_group: Option<String>,
    pub model: String,
    pub model_metadata: Value,
    pub system: String,
    pub tools: Vec<ToolSpec>,
    pub history_start: usize,
    pub history_end: usize,
    /// Earlier turns are sent without provider-specific continuation state.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub portable_history_before: Option<usize>,
    #[serde(default)]
    pub compaction: Option<Compaction>,
}

/// Bounded conversational evidence retained for an external Harness that
/// cannot load its protocol session after a daemon restart.
#[derive(Clone, Serialize, Deserialize)]
pub struct ExternalTurn {
    pub prompt: String,
    pub output: String,
}

#[derive(Clone, Default)]
struct SealCursor {
    ready: bool,
    turns: usize,
    requests: usize,
    dispatches: usize,
    inputs: BTreeSet<String>,
    completed: BTreeSet<String>,
    active_run: Option<String>,
    active_delivery: Option<String>,
    active_start: usize,
    compaction: Option<Compaction>,
}

#[derive(Clone, Default, Serialize, Deserialize)]
struct CheckpointHeader {
    #[serde(default)]
    format_version: u32,
    #[serde(default)]
    external_sessions: BTreeMap<String, String>,
    #[serde(default)]
    external_history: BTreeMap<String, Vec<ExternalTurn>>,
}

#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Session {
    #[serde(skip)]
    seal_cursor: SealCursor,
    #[serde(skip)]
    persisted_events: usize,
    #[serde(default)]
    pub dispatches: Vec<ToolDispatch>,
    #[serde(default)]
    pub events: Vec<SessionEvent>,
    #[serde(default)]
    pub compaction: Option<Compaction>,
    /// Written on every checkpoint. Zero means a checkpoint stored before this
    /// field existed, which is read as version one.
    #[serde(default)]
    pub format_version: u32,
    pub revision: u64,
    pub active_run: Option<String>,
    pub active_delivery: Option<String>,
    pub active_start: usize,
    pub inputs: BTreeMap<String, String>,
    pub turns: Vec<Turn>,
    pub requests: Vec<RequestRecord>,
    /// Delivery deduplication includes the source in the key, not just event ID.
    pub completed: BTreeMap<String, Report>,
    /// External Harness session handles keyed by provider or executor ID.
    /// The handles are opaque to the host and survive daemon restarts when
    /// the external provider supports loading a saved session.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub external_sessions: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub external_history: BTreeMap<String, Vec<ExternalTurn>>,
}
#[derive(Default, Serialize, Deserialize)]
pub struct OperatorInput {
    pub cursor: i64,
    pub messages: Vec<String>,
}

#[async_trait]
pub trait SessionStore: Send + Sync {
    async fn load(&self, id: &str) -> Result<Session>;
    /// Create at revision zero or append to exactly expected_revision. The stored
    /// revision must become expected_revision + 1, even for an empty session.
    async fn save(
        &self,
        id: &str,
        expected_revision: u64,
        checkpoint: &SessionCheckpoint,
    ) -> Result<()>;
    /// Host context has no operator authority. The cursor is checkpointed
    /// together with the context turn that consumed these updates.
    async fn peer_context(&self, _history: &[Turn]) -> Result<Option<Value>> {
        Ok(None)
    }
    async fn operator_input(&self) -> Result<OperatorInput> {
        Ok(OperatorInput::default())
    }
    async fn save_with_input(
        &self,
        id: &str,
        expected_revision: u64,
        checkpoint: &SessionCheckpoint,
        _cursor: i64,
        _closed: bool,
    ) -> Result<bool> {
        self.save(id, expected_revision, checkpoint).await?;
        Ok(true)
    }
}
#[derive(Default)]
pub struct MemorySessionStore(Mutex<BTreeMap<String, Session>>);
#[async_trait]
impl SessionStore for MemorySessionStore {
    async fn load(&self, id: &str) -> Result<Session> {
        Ok(self
            .0
            .lock()
            .map_err(|_| Error::new("session_storage"))?
            .get(id)
            .cloned()
            .unwrap_or_default()
            .loaded())
    }
    async fn save(
        &self,
        id: &str,
        revision: u64,
        checkpoint: &SessionCheckpoint,
    ) -> Result<()> {
        let mut all = self.0.lock().map_err(|_| Error::new("session_storage"))?;
        let previous = all.get(id).cloned();
        if previous.as_ref().map_or(0, |session| session.revision) != revision {
            return Err(Error::new("session_conflict"));
        }
        let mut session = previous.unwrap_or_default();
        if checkpoint.events_from != session.events.len() {
            return Err(Error::new("session_history_rewritten"));
        }
        let header: CheckpointHeader = serde_json::from_value(checkpoint.header.clone())
            .map_err(|_| Error::new("session_storage"))?;
        session.format_version = header.format_version;
        session.external_sessions = header.external_sessions;
        session.external_history = header.external_history;
        for event in &checkpoint.events {
            session.events.push(
                serde_json::from_value(event.clone())
                    .map_err(|_| Error::new("session_storage"))?,
            );
        }
        let mut rebuilt = session.replay(session.events.len())?;
        rebuilt.revision = revision + 1;
        rebuilt.persisted_events = rebuilt.events.len();
        all.insert(id.into(), rebuilt);
        Ok(())
    }
}
impl Session {
    pub fn loaded(mut self) -> Self {
        self.persisted_events = self.events.len();
        self.seal_cursor = SealCursor::default();
        self
    }

    pub fn checkpoint_delta(&self) -> Result<SessionCheckpoint> {
        if self.persisted_events > self.events.len() {
            return Err(Error::new("session_history_rewritten"));
        }
        let events = self.events[self.persisted_events..]
            .iter()
            .map(|event| serde_json::to_value(event).map_err(|_| Error::new("session_storage")))
            .collect::<Result<Vec<_>>>()?;
        let header = serde_json::to_value(CheckpointHeader {
            format_version: self.format_version,
            external_sessions: self.external_sessions.clone(),
            external_history: self.external_history.clone(),
        })
        .map_err(|_| Error::new("session_storage"))?;
        Ok(SessionCheckpoint {
            header,
            events_from: self.persisted_events,
            events,
        })
    }

    /// Build the projection at an event cursor without replaying side effects.
    pub fn replay(&self, through: usize) -> Result<Self> {
        self.ensure_supported()?;
        let events = self
            .events
            .get(..through)
            .ok_or_else(|| Error::new("event_not_found"))?;
        let mut out = Self {
            format_version: FORMAT_VERSION,
            external_sessions: self.external_sessions.clone(),
            external_history: self.external_history.clone(),
            ..Self::default()
        };
        for event in events {
            out.turns.extend(event.turns.clone());
            out.requests.extend(event.requests.clone());
            out.dispatches.extend(event.dispatches.clone());
            out.inputs.extend(event.inputs.clone());
            out.completed.extend(event.completed.clone());
            out.active_run = event.active_run.clone();
            out.active_delivery = event.active_delivery.clone();
            out.active_start = event.active_start;
            out.compaction = event.compaction.clone();
        }
        out.events = events.to_vec();
        Ok(out)
    }

    /// Fork only settled boundaries; saving uses a new host-chosen session ID.
    /// Delivery receipts remain inherited so historical effects are not retried.
    pub fn fork(&self, through: usize) -> Result<Self> {
        let out = self.replay(through)?;
        if out.active_run.is_some() {
            return Err(Error::new("session_busy"));
        }
        Ok(out)
    }

    /// Compact the next model projection, never the immutable evidence. Only
    /// complete runs can be summarized, leaving a user-led suffix.
    pub fn compact(&mut self, through: usize, summary: String) -> Result<()> {
        if self.active_run.is_some() {
            return Err(Error::new("session_busy"));
        }
        if summary.trim().is_empty()
            || through == 0
            || through > self.turns.len()
            || (through < self.turns.len() && !matches!(self.turns[through], Turn::User(_)))
            || self
                .compaction
                .as_ref()
                .is_some_and(|c| through < c.through)
        {
            return Err(Error::new("invalid_compaction"));
        }
        let mut boundary = 0;
        let settled = self.events.iter().any(|e| {
            boundary += e.turns.len();
            boundary == through && e.active_run.is_none()
        });
        if !settled {
            return Err(Error::new("invalid_compaction"));
        }
        let generations = self
            .compaction
            .as_ref()
            .map_or(1, |current| current.generations.saturating_add(1));
        self.compaction = Some(Compaction {
            through,
            summary,
            generations,
        });
        self.seal()?;
        Ok(())
    }

    /// Called by durable stores in the same transaction as revision fencing.
    pub fn validate_append(&self, previous: &Self) -> Result<()> {
        if !json_prefix(&self.turns, &previous.turns)
            || !json_prefix(&self.requests, &previous.requests)
            || !json_prefix(&self.dispatches, &previous.dispatches)
            || !json_prefix(&self.events, &previous.events)
        {
            return Err(Error::new("session_history_rewritten"));
        }
        Ok(())
    }

    /// Seal new projection facts into one immutable event. The first seal after
    /// loading validates the whole log once; later checkpoints only inspect the
    /// suffix added since the previous seal.
    pub fn seal(&mut self) -> Result<()> {
        self.ensure_supported()?;
        if !self.seal_cursor.ready {
            let old = self.replay(self.events.len())?;
            if !json_prefix(&self.turns, &old.turns)
                || !json_prefix(&self.requests, &old.requests)
                || !json_prefix(&self.dispatches, &old.dispatches)
                || old
                    .inputs
                    .iter()
                    .any(|(k, v)| self.inputs.get(k) != Some(v))
                || old.completed.iter().any(|(k, v)| {
                    serde_json::to_value(self.completed.get(k)).ok()
                        != serde_json::to_value(Some(v)).ok()
                })
            {
                return Err(Error::new("session_history_rewritten"));
            }
            self.seal_cursor = SealCursor {
                ready: true,
                turns: old.turns.len(),
                requests: old.requests.len(),
                dispatches: old.dispatches.len(),
                inputs: old.inputs.keys().cloned().collect(),
                completed: old.completed.keys().cloned().collect(),
                active_run: old.active_run,
                active_delivery: old.active_delivery,
                active_start: old.active_start,
                compaction: old.compaction,
            };
        }
        let cursor = self.seal_cursor.clone();
        if self.turns.len() < cursor.turns
            || self.requests.len() < cursor.requests
            || self.dispatches.len() < cursor.dispatches
        {
            return Err(Error::new("session_history_rewritten"));
        }
        let event = SessionEvent {
            at_ms: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis() as u64,
            turns: self.turns[cursor.turns..].to_vec(),
            requests: self.requests[cursor.requests..].to_vec(),
            dispatches: self.dispatches[cursor.dispatches..].to_vec(),
            inputs: self
                .inputs
                .iter()
                .filter(|(k, _)| !cursor.inputs.contains(*k))
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect(),
            completed: self
                .completed
                .iter()
                .filter(|(k, _)| !cursor.completed.contains(*k))
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect(),
            active_run: self.active_run.clone(),
            active_delivery: self.active_delivery.clone(),
            active_start: self.active_start,
            compaction: self.compaction.clone(),
        };
        if !event.turns.is_empty()
            || !event.requests.is_empty()
            || !event.dispatches.is_empty()
            || !event.inputs.is_empty()
            || !event.completed.is_empty()
            || self.active_run != cursor.active_run
            || self.active_delivery != cursor.active_delivery
            || self.active_start != cursor.active_start
            || serde_json::to_value(&self.compaction).ok()
                != serde_json::to_value(&cursor.compaction).ok()
        {
            self.events.push(event);
        }
        self.seal_cursor = SealCursor {
            ready: true,
            turns: self.turns.len(),
            requests: self.requests.len(),
            dispatches: self.dispatches.len(),
            inputs: self.inputs.keys().cloned().collect(),
            completed: self.completed.keys().cloned().collect(),
            active_run: self.active_run.clone(),
            active_delivery: self.active_delivery.clone(),
            active_start: self.active_start,
            compaction: self.compaction.clone(),
        };
        self.format_version = FORMAT_VERSION;
        Ok(())
    }
    /// Refuse a checkpoint written by a newer harness. Reading an unknown shape
    /// as if it were current would corrupt history, so the caller fails instead.
    pub fn ensure_supported(&self) -> Result<()> {
        if self.format_version != 0 && self.format_version != FORMAT_VERSION {
            return Err(Error::new("session_format_unsupported"));
        }
        Ok(())
    }
    /// Reconstruct an exact admitted model request from immutable history plus
    /// its prompt/tool snapshot. No provider request depends on hidden state.
    pub fn request_input(&self, index: usize) -> Result<ModelInput> {
        let r = self
            .requests
            .get(index)
            .ok_or_else(|| Error::new("request_not_found"))?;
        if let Some(input) = &r.override_input {
            return Ok(input.clone());
        }
        let history = self
            .turns
            .get(r.history_start..r.history_end)
            .ok_or_else(|| Error::new("invalid_session_history"))?;
        let portable_before = r.portable_history_before.unwrap_or(0).saturating_sub(r.history_start);
        let mut input = Self::project(history, r.compaction.as_ref(), &r.system, &r.tools, portable_before)?;
        crate::context::project(&mut input)?;
        Ok(input)
    }

    pub(crate) fn project(
        history: &[Turn],
        compaction: Option<&Compaction>,
        system: &str,
        tools: &[ToolSpec],
        mut portable_before: usize,
    ) -> Result<ModelInput> {
        let projected;
        let history = if let Some(c) = compaction {
            let suffix = history
                .get(c.through..)
                .ok_or_else(|| Error::new("invalid_compaction"))?;
            let mut prefix = vec![Turn::User(format!(
                "Conversation summary (historical context): {}",
                c.summary
            ))];
            // A long tool loop can be compacted mid-run. Keep its original user
            // request verbatim, outside the generated summary.
            if !suffix.is_empty()
                && !matches!(suffix.first(), Some(Turn::User(_)))
                && let Some(index) = history[..c.through]
                    .iter()
                    .rposition(|t| matches!(t, Turn::User(_)))
            {
                prefix.push(history[index].clone());
                prefix.extend(
                    history[index + 1..c.through]
                        .iter()
                        .take_while(|t| matches!(t, Turn::Context(_)))
                        .cloned(),
                );
            }
            portable_before = portable_before.saturating_sub(c.through) + prefix.len();
            projected = [prefix, suffix.to_vec()].concat();
            &projected[..]
        } else {
            history
        };
        let Some(Turn::User(text)) = history.first() else {
            return Err(Error::new("invalid_session_history"));
        };
        let turns = history.iter().enumerate().skip(1).filter_map(|(index, turn)| {
            if index < portable_before && let Turn::Assistant(reply) = turn {
                if reply.text.is_empty() && reply.calls.is_empty() {
                    return None;
                }
                let mut reply = reply.clone();
                reply.continuation = Value::Null;
                reply.reasoning = None;
                return Some(Turn::Assistant(reply));
            }
            Some(turn.clone())
        }).collect();
        Ok(ModelInput {
            system: system.to_owned(),
            tools: tools.to_vec(),
            text: text.clone(),
            turns,
        })
    }

    pub(crate) async fn checkpoint(&mut self, store: &dyn SessionStore, id: &str) -> Result<()> {
        self.seal()?;
        let checkpoint = self.checkpoint_delta()?;
        store.save(id, self.revision, &checkpoint).await?;
        self.revision += 1;
        self.persisted_events = self.events.len();
        Ok(())
    }
    pub(crate) async fn checkpoint_input(
        &mut self,
        store: &dyn SessionStore,
        id: &str,
        cursor: i64,
        closed: bool,
    ) -> Result<bool> {
        let events_before = self.events.len();
        let cursor_before = self.seal_cursor.clone();
        self.seal()?;
        let checkpoint = self.checkpoint_delta()?;
        if !store
            .save_with_input(id, self.revision, &checkpoint, cursor, closed)
            .await?
        {
            self.events.truncate(events_before);
            self.seal_cursor = cursor_before;
            return Ok(false);
        }
        self.revision += 1;
        self.persisted_events = self.events.len();
        Ok(true)
    }

    /// Complete protocol pairs without pretending an interrupted tool succeeded.
    /// Undispatched calls are marked not started; a persisted tool-start with
    /// no result remains uncertain and is never replayed here.
    pub(crate) fn settle_pending(&mut self, code: &str) {
        let safe = code == "interrupted_before_dispatch";
        let mut pending: BTreeMap<String, Call> = BTreeMap::new();
        for turn in &self.turns {
            match turn {
                Turn::Assistant(reply) => {
                    for call in &reply.calls {
                        pending.insert(call.id.clone(), call.clone());
                    }
                }
                Turn::Tools(results) => {
                    for result in results {
                        pending.remove(&result.call.id);
                    }
                }
                Turn::User(_) | Turn::Context(_) => {}
            }
        }
        if !pending.is_empty() {
            self.turns.push(Turn::Tools(pending.into_values().map(|call| {
                let (output, execution) = if safe {
                    (
                        ToolOutput {
                            changed: false,
                            content: json!({"error":code,"message":"This tool call did not start. Retry it only if it is still needed."}),
                        },
                        ToolExecution::NotStarted,
                    )
                } else {
                    (
                        ToolOutput {
                            changed: false,
                            content: json!({"error":code,"message":"No durable result is available. Inspect the destination before attempting this operation again; it may already have taken effect."}),
                        },
                        ToolExecution::Unknown,
                    )
                };
                let receipt = ToolReceipt::from_output(&output, execution, true, &ToolProgress::default(), None);
                Observation { call, output, receipt: Some(receipt) }
            }).collect()));
        }
    }

    fn settle_recovery_pending(
        &mut self,
        run: &str,
        effects: &BTreeMap<String, ToolEffectResolution>,
    ) -> bool {
        let mut pending: BTreeMap<String, Call> = BTreeMap::new();
        for turn in &self.turns {
            match turn {
                Turn::Assistant(reply) => {
                    for call in &reply.calls {
                        pending.insert(call.id.clone(), call.clone());
                    }
                }
                Turn::Tools(results) => {
                    for result in results {
                        pending.remove(&result.call.id);
                    }
                }
                Turn::User(_) | Turn::Context(_) => {}
            }
        }
        let mut unresolved_effectful = false;
        let mut observations = Vec::new();
        for (id, call) in pending {
            let dispatch = self
                .dispatches
                .iter()
                .rev()
                .find(|dispatch| dispatch.run_id == run && dispatch.effective.id == id);
            let resolution = match effects.get(&id) {
                Some(ToolEffectResolution::Committed) => ToolEffectResolution::Committed,
                Some(ToolEffectResolution::NotStarted) => ToolEffectResolution::NotStarted,
                _ if dispatch.is_none_or(|dispatch| dispatch.denied.is_some()) => {
                    ToolEffectResolution::NotStarted
                }
                _ if dispatch
                    .is_some_and(|dispatch| dispatch.effect_policy == ToolEffectPolicy::Effectful) =>
                {
                    unresolved_effectful = true;
                    ToolEffectResolution::Unknown
                }
                // An idempotent write may already have run even when its final
                // ledger write did not land. Never tell the model it never started.
                _ => ToolEffectResolution::Unknown,
            };
            let (output, execution, effect_committed) = match resolution {
                ToolEffectResolution::Committed => (
                    ToolOutput {
                        changed: true,
                        content: json!({
                            "reconciled": "committed",
                            "message": "This tool call was confirmed committed before interruption. Do not repeat it; inspect its saved effect if details are needed."
                        }),
                    },
                    ToolExecution::Dispatched,
                    true,
                ),
                ToolEffectResolution::NotStarted => (
                    ToolOutput {
                        changed: false,
                        content: json!({
                            "error": "interrupted_before_dispatch",
                            "message": "This tool call did not start. Retry it only if it is still needed."
                        }),
                    },
                    ToolExecution::NotStarted,
                    false,
                ),
                ToolEffectResolution::Unknown => (
                    ToolOutput {
                        changed: false,
                        content: json!({
                            "error": "interrupted_outcome_unknown",
                            "message": "No durable result is available. Inspect the destination before attempting this operation again; it may already have taken effect."
                        }),
                    },
                    ToolExecution::Unknown,
                    false,
                ),
            };
            let progress = ToolProgress::default();
            if effect_committed {
                progress.observe_effects();
                progress.effect_committed();
            }
            let receipt = ToolReceipt::from_output(&output, execution, true, &progress, None);
            observations.push(Observation {
                call,
                output,
                receipt: Some(receipt),
            });
        }
        if !observations.is_empty() {
            self.turns.push(Turn::Tools(observations));
        }
        unresolved_effectful
    }
}

fn json_prefix<T: Serialize>(values: &[T], prefix: &[T]) -> bool {
    values
        .get(..prefix.len())
        .is_some_and(|v| serde_json::to_value(v).ok() == serde_json::to_value(prefix).ok())
}
/// Call only after the host has established that the named run is no longer
/// live. Revision fencing prevents concurrent recovery from overwriting a run.
/// This does NOT execute tools, discard receipts, or claim exactly-once effects.
pub async fn recover_interrupted(store: &dyn SessionStore, id: &str, run: &str) -> Result<()> {
    recover_interrupted_with(store, id, run, false, &BTreeMap::new()).await
}

/// Settle a lost turn as safe to continue only when every effectful tool
/// dispatch from this run was confirmed committed by its effect ledger or
/// denied before execution. Returns the step result and appends recovery
/// observations for pending calls.
pub async fn recover_before_dispatch(store: &dyn SessionStore, id: &str, run: &str) -> Result<()> {
    recover_before_dispatch_with(store, id, run, &BTreeMap::new()).await
}

pub async fn recover_before_dispatch_with(
    store: &dyn SessionStore,
    id: &str,
    run: &str,
    effects: &BTreeMap<String, ToolEffectResolution>,
) -> Result<()> {
    recover_interrupted_with(store, id, run, true, effects).await
}

async fn recover_interrupted_with(
    store: &dyn SessionStore,
    id: &str,
    run: &str,
    retry_safe: bool,
    effects: &BTreeMap<String, ToolEffectResolution>,
) -> Result<()> {
    let mut session = store.load(id).await?;
    session.ensure_supported()?;
    if session.active_run.as_deref() != Some(run) {
        return Err(Error::new("session_conflict"));
    }
    let observations = session
        .turns
        .get(session.active_start..)
        .ok_or_else(|| Error::new("invalid_session_history"))?
        .iter()
        .filter_map(|t| match t {
            Turn::Tools(results) => Some(results.clone()),
            _ => None,
        })
        .flatten()
        .collect();
    let unresolved_effectful = if retry_safe {
        session.settle_recovery_pending(run, effects)
    } else {
        session.settle_pending("interrupted_outcome_unknown");
        true
    };
    let error = if retry_safe && !unresolved_effectful {
        "interrupted_before_dispatch"
    } else {
        "interrupted_outcome_unknown"
    };
    if let Some(delivery) = session.active_delivery.take() {
        session.completed.insert(
            delivery,
            Report {
                wait: None,
                question: None,
                run_id: run.into(),
                output: None,
                error: Some(Error::new(error)),
                observations,
                usage: None,
                generation_ms: 0,
                execution_ms: None,
                metadata: Value::Null,
            },
        );
    }
    session.active_run = None;
    session.checkpoint(store, id).await
}
