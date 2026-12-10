//! Built-in organization capabilities share the same immutable binding contract as packages.
use serde_json::Value;
pub fn system_packages() -> Vec<Value> {
    vec![crate::messaging::package(), crate::workspaces::package()]
}
pub fn package(id: &str) -> Option<Value> {
    match id {
        "platform.workspace" => Some(crate::workspaces::package()),
        "platform.messaging" => Some(crate::messaging::package()),
        _ => None,
    }
}
