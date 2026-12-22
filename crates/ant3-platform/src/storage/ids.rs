use ant3_storage::error::PResult;
use crate::store::Store;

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
    pub(crate) fn resolve(self, tx: &rusqlite::Transaction<'_>, id: &str) -> PResult<Option<String>> {
        let kind = match self {
            Self::Task => ant3_storage::repositories::resource_ids::ResourceKind::Task,
            Self::Fleet => ant3_storage::repositories::resource_ids::ResourceKind::Fleet,
            Self::Instance => ant3_storage::repositories::resource_ids::ResourceKind::Instance,
            Self::Run => ant3_storage::repositories::resource_ids::ResourceKind::Run,
            Self::Operation => ant3_storage::repositories::resource_ids::ResourceKind::Operation,
            Self::Message => ant3_storage::repositories::resource_ids::ResourceKind::Message,
            Self::Artifact => ant3_storage::repositories::resource_ids::ResourceKind::Artifact,
        };
        ant3_storage::repositories::resource_ids::resolve(tx, kind, id)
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
