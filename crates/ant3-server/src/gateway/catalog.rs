use crate::link::{RouteCatalog, RouteCatalogStore};
use ant3_storage::Database;
use anyhow::Result;
use std::path::Path;

/// Persists the route catalog of an already paired environment through Storage.
pub struct StoredRouteCatalog {
    storage: Database,
    environment_id: String,
}

impl StoredRouteCatalog {
    pub fn open(database: &Path, environment_id: String) -> Result<Self> {
        Ok(Self {
            storage: Database::open(database)?,
            environment_id,
        })
    }
}

impl RouteCatalogStore for StoredRouteCatalog {
    fn load(&self) -> Result<Option<RouteCatalog>> {
        self.storage
            .linked_route_catalog(&self.environment_id)?
            .map(|json| serde_json::from_str(&json).map_err(Into::into))
            .transpose()
    }

    fn save(&self, catalog: &RouteCatalog) -> Result<()> {
        let json = serde_json::to_string(catalog)?;
        self.storage
            .save_linked_route_catalog(&self.environment_id, &json)?;
        Ok(())
    }
}
