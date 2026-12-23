use crate::store::Store;
pub use ant3_storage::registry::resources::ResourceKind as ResourceId;

impl Store {
    pub fn canonical_id(
        &self,
        resource: ResourceId,
        id: String,
    ) -> ant3_storage::error::PResult<String> {
        Ok(self
            .database()
            .resolve_resource(resource, &id)?
            .unwrap_or(id))
    }
}
