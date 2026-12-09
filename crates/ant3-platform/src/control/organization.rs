//! Built-in organization capabilities share the same immutable binding contract as packages.
use crate::{domain::*, store::Store};
use ant3::Tool;
use serde_json::Value;
use std::sync::Arc;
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
pub fn tools(snapshot: &Value, store: Store, run: &str) -> PResult<Vec<Arc<dyn Tool>>> {
    let id = snapshot["id"].as_str().unwrap_or_default();
    if package(id).as_ref() != Some(snapshot) {
        return Err(fault(409, "organization_plugin_snapshot_unsupported"));
    }
    Ok(match id {
        "platform.workspace" => crate::workspaces::tools(store, run),
        "platform.messaging" => vec![crate::messaging::tool(store, run)],
        _ => return Err(fault(404, "builtin_plugin_not_found")),
    })
}