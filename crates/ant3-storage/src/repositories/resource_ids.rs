//! Canonical resource identifier lookup.
use crate::PResult;
use ant3_plugin_api::identity::id_suffix;
use rusqlite::{OptionalExtension, Transaction, params};

#[derive(Clone, Copy)]
pub enum ResourceKind {
    Task,
    Fleet,
    Instance,
    Run,
    Operation,
    Message,
    Artifact,
}

pub fn resolve(tx: &Transaction<'_>, resource: ResourceKind, id: &str) -> PResult<Option<String>> {
    let (table, column, prefix) = match resource {
        ResourceKind::Task => ("board_tasks", "id", "task_"),
        ResourceKind::Fleet => ("fleets", "id", "fleet_"),
        ResourceKind::Instance => ("instances", "id", "agent_"),
        ResourceKind::Run => ("runs", "id", "run_"),
        ResourceKind::Operation => ("commands", "operation_id", "operation_"),
        ResourceKind::Message => ("messages", "id", "message_"),
        ResourceKind::Artifact => ("workspace_artifacts", "id", "fileartifact_"),
    };
    let Some(suffix) = id_suffix(id, prefix) else {
        return Ok(None);
    };
    let alias = if suffix == id {
        format!("{prefix}{suffix}")
    } else {
        suffix.to_owned()
    };
    Ok(tx.query_row(
        &format!("SELECT {column} FROM {table} WHERE {column} IN (?1,?2) ORDER BY {column} <> ?1 LIMIT 1"),
        params![id,alias], |row| row.get(0),
    ).optional()?)
}
