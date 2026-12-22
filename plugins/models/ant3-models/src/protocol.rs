//! Wire protocol selected for a model service.
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum Protocol {
    // Legacy persisted snapshots and offline test fixtures; unavailable in the service.
    Demo,
    CodexCli,
    OpenaiCompatible,
    OpenaiResponses,
    Anthropic,
}
