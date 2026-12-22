use ant3_storage::error::PResult;
use crate::store::Store;
use ant3_plugin_api::identity::id_suffix;
use rusqlite::{Connection, OptionalExtension, params};

#[derive(Clone, Copy)]
pub enum ResourceId {
    Task,
    Fleet,
    Instance,
    Run,
    Operation,
    Message,
    Artifact,
}

impl ResourceId {
    pub(crate) fn resolve(self, db: &Connection, id: &str) -> PResult<Option<String>> {
        let (table, column, prefix) = match self {
            Self::Task => ("board_tasks", "id", "task_"),
            Self::Fleet => ("fleets", "id", "fleet_"),
            Self::Instance => ("instances", "id", "agent_"),
            Self::Run => ("runs", "id", "run_"),
            Self::Operation => ("commands", "operation_id", "operation_"),
            Self::Message => ("messages", "id", "message_"),
            Self::Artifact => ("workspace_artifacts", "id", "fileartifact_"),
        };
        let Some(suffix) = id_suffix(id, prefix) else {
            return Ok(None);
        };
        let alias = if suffix == id {
            format!("{prefix}{suffix}")
        } else {
            suffix.to_owned()
        };
        Ok(db
            .query_row(
                &format!(
                    "SELECT {column} FROM {table} WHERE {column} IN (?1,?2)
                      ORDER BY {column} <> ?1 LIMIT 1"
                ),
                params![id, alias],
                |row| row.get(0),
            )
            .optional()?)
    }
}

impl Store {
    pub fn canonical_id(&self, resource: ResourceId, id: String) -> PResult<String> {
        let kind = match resource {
            ResourceId::Task => ant3_storage::registry::resources::ResourceKind::Task,
            ResourceId::Fleet => ant3_storage::registry::resources::ResourceKind::Fleet,
            ResourceId::Instance => ant3_storage::registry::resources::ResourceKind::Instance,
            ResourceId::Run => ant3_storage::registry::resources::ResourceKind::Run,
            ResourceId::Operation => ant3_storage::registry::resources::ResourceKind::Operation,
            ResourceId::Message => ant3_storage::registry::resources::ResourceKind::Message,
            ResourceId::Artifact => ant3_storage::registry::resources::ResourceKind::Artifact,
        };
        Ok(self.database().resolve_resource(kind, &id)?.unwrap_or(id))
    }
}
