//! Structured execution evidence passed to memory persistence.

use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Evidence {
    pub requests: Vec<String>,
    pub receipts: Vec<Value>,
    pub successful: bool,
}
