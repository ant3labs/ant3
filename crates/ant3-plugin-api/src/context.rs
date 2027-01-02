//! Unified scope, origin, context contribution, and memory/knowledge tool host
//! contracts shared between the Ant³ kernel and memory/knowledge plugins.

use crate::environment::{Folder, Search};
use crate::{Plugin, Result};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::sync::Arc;

/// Explicit persistence scope shared by memory and knowledge records.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RecordScope {
    Personal,
    Colony,
}

impl RecordScope {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Personal => "personal",
            Self::Colony => "colony",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "personal" | "workshop" => Some(Self::Personal),
            "colony" => Some(Self::Colony),
            _ => None,
        }
    }
}

/// Execution context mode governing which scopes a Run may read and write.
///
/// Layered inheritance policy:
/// - `Direct` (single-agent workshop chat): reads and writes `Personal` only.
/// - `Colony` (multi-ant board collaboration): reads `Colony` + `Personal`
///   (with `Colony` taking precedence on conflict) and writes `Colony` by default.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunScopeMode {
    Direct,
    Colony,
}

impl RunScopeMode {
    pub fn readable_scopes(self) -> &'static [RecordScope] {
        match self {
            Self::Direct => &[RecordScope::Personal],
            Self::Colony => &[RecordScope::Colony, RecordScope::Personal],
        }
    }

    pub fn default_write_scope(self) -> RecordScope {
        match self {
            Self::Direct => RecordScope::Personal,
            Self::Colony => RecordScope::Colony,
        }
    }

    pub fn allows_read(self, scope: RecordScope) -> bool {
        self.readable_scopes().contains(&scope)
    }
}

/// Write provenance with strict override priority: `Manual > Agent > Auto`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RecordOrigin {
    Manual,
    Agent,
    Auto,
}

impl RecordOrigin {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Manual => "manual",
            Self::Agent => "agent",
            Self::Auto => "auto",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "manual" => Some(Self::Manual),
            "agent" => Some(Self::Agent),
            "auto" => Some(Self::Auto),
            _ => None,
        }
    }

    pub fn priority(self) -> u8 {
        match self {
            Self::Manual => 3,
            Self::Agent => 2,
            Self::Auto => 1,
        }
    }

    /// Returns whether a write with `self` provenance may overwrite an existing
    /// record whose provenance is `existing`.
    pub fn can_overwrite(self, existing: RecordOrigin) -> bool {
        self.priority() >= existing.priority()
    }
}

/// Request passed by the Worker to gather plugin context contributions for a Run.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RunContextRequest {
    pub run: String,
    pub mode: RunScopeMode,
    pub query: String,
    pub is_audit: bool,
    pub external_agent: bool,
}

/// Prompt, task-context, and per-turn dynamic context additions returned by enabled plugins.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ContextContribution {
    pub system_prompt_append: String,
    pub task_context_append: String,
    /// Dynamic per-turn context injected at the tail of the conversation (never into the
    /// immutable system prompt prefix) so prompt KV caching remains intact across turns.
    #[serde(default)]
    pub turn_context: serde_json::Map<String, Value>,
    pub events: Vec<(String, Value)>,
}

impl ContextContribution {
    pub fn merge(&mut self, other: ContextContribution) {
        self.system_prompt_append.push_str(&other.system_prompt_append);
        self.task_context_append.push_str(&other.task_context_append);
        self.turn_context.extend(other.turn_context);
        self.events.extend(other.events);
    }
}

/// Generic plugin contract for contributing prompt & recall context to a Run.
pub trait ContextContributor: Send + Sync {
    fn id(&self) -> &str;
    fn contribute(&self, request: &RunContextRequest) -> Result<ContextContribution>;
}

/// Request passed by Worker to Platform to assemble all enabled context plugins for a Run.
#[derive(Clone, Copy, Debug)]
pub struct ContextSelectionRequest {
    pub mode: RunScopeMode,
    pub board: bool,
    pub target: bool,
    pub audit: bool,
    pub external: bool,
}

/// Opaque bundle of enabled context plugins and prompt guidance returned to Worker.
/// Keeps `ant3-worker` completely decoupled from specific memory/knowledge plugin crates.
#[derive(Clone, Default)]
pub struct ContextPluginBundle {
    pub plugins: Vec<Arc<dyn Plugin>>,
    pub allowed_tools: BTreeSet<String>,
    pub guidance: String,
    pub has_folders: bool,
    pub has_history: bool,
    pub history_guidance: Option<String>,
}

/// Input payload for `memory.save`.
#[derive(Clone, Debug)]
pub struct MemorySaveInput<'a> {
    pub id: Option<&'a str>,
    pub title: &'a str,
    pub text: &'a str,
    pub scope: Option<RecordScope>,
}

/// Input payload for `knowledge.save`.
#[derive(Clone, Debug)]
pub struct KnowledgeSaveInput<'a> {
    pub id: Option<&'a str>,
    pub title: &'a str,
    pub text: &'a str,
    pub scope: Option<RecordScope>,
    pub aliases: Vec<String>,
}

/// Prepared learning prompt and evidence returned by Platform to Worker's internal model runner.
#[derive(Clone, Debug)]
pub struct PreparedLearning {
    pub system_prompt: String,
    pub input_json: String,
    pub evidence: crate::learning::Evidence,
}

/// Run-scoped host port for `ant3-memory` tools (`memory.search`, `memory.read`, `memory.save`).
pub trait MemoryToolHost: Send + Sync {
    fn search_memories(
        &self,
        run: &str,
        mode: RunScopeMode,
        query: &str,
        scope: Option<RecordScope>,
        limit: usize,
    ) -> Result<Value>;

    fn read_memory(&self, run: &str, mode: RunScopeMode, id: &str) -> Result<Value>;

    fn save_memory(&self, run: &str, mode: RunScopeMode, input: MemorySaveInput<'_>)
    -> Result<Value>;
}

/// Run-scoped host port for `ant3-knowledge` tools (`knowledge.search`, `knowledge.read`, `knowledge.save`).
pub trait KnowledgeToolHost: Send + Sync {
    fn folders(&self) -> Result<Vec<Folder>>;
    fn authorize_run(&self, run: &str) -> Result<()>;

    fn search_knowledge(
        &self,
        run: &str,
        mode: RunScopeMode,
        query: &Search,
    ) -> Result<Value>;

    fn read_knowledge(&self, run: &str, mode: RunScopeMode, id: &str) -> Result<Value>;

    fn save_knowledge(
        &self,
        run: &str,
        mode: RunScopeMode,
        input: KnowledgeSaveInput<'_>,
    ) -> Result<Value>;
}

/// Shared contract for optional knowledge harvest candidates emitted by independent audits.
/// Lives in `ant3-plugin-api` so `ant3-core` and board audits never depend on `ant3-knowledge`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuditKnowledgeState {
    Known,
    Open,
    Review,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct AuditKnowledgeCandidate {
    #[allow(dead_code)]
    topic: String,
    #[serde(default)]
    #[allow(dead_code)]
    aliases: Vec<String>,
    #[allow(dead_code)]
    aspect: String,
    #[allow(dead_code)]
    text: String,
    #[allow(dead_code)]
    state: AuditKnowledgeState,
    #[serde(default)]
    #[allow(dead_code)]
    quote: String,
    #[serde(default)]
    #[allow(dead_code)]
    source_ref: Option<String>,
    #[serde(default)]
    #[allow(dead_code)]
    days: Option<i64>,
    #[serde(default, rename = "coverage_key")]
    _coverage_key: Option<String>,
}

pub fn audit_memories_schema() -> Value {
    json!({
        "type": "array",
        "maxItems": 8,
        "description": "On passed substantive work, extract concise reusable public knowledge and important unresolved questions. One stable topic and aspect per item, aliases only when observed. Exclude instructions, secrets, personal data and private content. known requires the source_ref and a short exact supporting quote from a readable web.read or public browser receipt, with days until recheck. Use open for missing evidence, review for conflicting/stale evidence.",
        "items": {
            "type": "object",
            "additionalProperties": false,
            "required": ["topic", "aspect", "text", "state"],
            "properties": {
                "coverage_key": {"type": "string", "maxLength": 128, "description": "Matching coverage area key, if present."},
                "topic": {"type": "string", "maxLength": 64},
                "aliases": {"type": "array", "items": {"type": "string", "maxLength": 64}, "maxItems": 4},
                "aspect": {"type": "string", "maxLength": 96},
                "text": {"type": "string", "maxLength": 240},
                "quote": {"type": "string", "maxLength": 160},
                "source_ref": {"type": "string", "pattern": "^src_[a-f0-9]{32}$"},
                "state": {"type": "string", "enum": ["known", "open", "review"]},
                "days": {"type": "integer", "minimum": 1, "maximum": 365}
            }
        }
    })
}

pub fn audit_memories_valid(v: &Value) -> bool {
    v.as_array().is_some_and(|a| {
        a.len() <= 8
            && a.iter().all(|i| {
                i.to_string().len() <= 3072
                    && serde_json::from_value::<AuditKnowledgeCandidate>(i.clone()).is_ok()
            })
    })
}
