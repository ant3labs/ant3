//! Read-only imported-history request contract.

use serde::Deserialize;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Lookup {
    pub query: Option<String>,
    pub project: Option<String>,
    pub session: Option<SessionRef>,
    pub message_index: Option<u32>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionRef {
    pub provider_id: String,
    pub source: String,
    pub session_id: String,
}
