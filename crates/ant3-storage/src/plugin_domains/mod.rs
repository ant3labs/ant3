//! Manifest-declared plugin storage domains.
//!
//! Storage owns validation, generated SQLite DDL, schema upgrades, quotas,
//! record CRUD and host-approved read-only views. Plugins receive only the
//! plugin-scoped [`StorageAccess`] contract from `ant3-plugin-api`.
mod records;
mod registry;
mod schema;

use crate::Database;
use crate::error::fault;
use ant3_plugin_api::contribution::StorageScope;
use ant3_plugin_api::storage::{
    DomainPage, DomainQuery, DomainRecord, DomainTransaction, StorageAccess,
};
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::sync::Arc;

pub use schema::{
    DEFAULT_QUERY_LIMIT, MAX_DOMAIN_BYTES, MAX_DOMAINS_PER_PLUGIN, MAX_QUERY_LIMIT,
    MAX_RECORD_BYTES, MAX_RECORDS_PER_DOMAIN, MAX_TOTAL_DOMAINS,
};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DomainInfo {
    pub plugin_id: String,
    pub domain: String,
    pub table_name: String,
    pub scope: StorageScope,
    pub schema_version: i64,
    pub schema_hash: String,
    pub record_count: i64,
    pub data_bytes: i64,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DomainUninstallResult {
    pub plugin_id: String,
    pub domain: String,
    pub table_name: String,
    pub cleanup: bool,
    pub retained: bool,
    pub dropped_records: i64,
    pub dropped_bytes: i64,
}

struct PluginDomainStorage {
    database: Database,
    plugin_id: String,
}

impl StorageAccess for PluginDomainStorage {
    fn plugin_id(&self) -> &str {
        &self.plugin_id
    }

    fn get(
        &self,
        domain: &str,
        workshop_id: Option<&str>,
        id: &str,
    ) -> ant3_plugin_api::Result<Option<DomainRecord>> {
        self.database
            .plugin_domain_get(&self.plugin_id, domain, workshop_id, id)
            .map_err(|error| error.1)
    }

    fn create(
        &self,
        domain: &str,
        workshop_id: Option<&str>,
        id: Option<&str>,
        values: Map<String, Value>,
    ) -> ant3_plugin_api::Result<DomainRecord> {
        self.database
            .plugin_domain_create(
                &self.plugin_id,
                domain,
                workshop_id,
                id,
                &values,
                crate::now(),
            )
            .map_err(|error| error.1)
    }

    fn update(
        &self,
        domain: &str,
        workshop_id: Option<&str>,
        id: &str,
        expected_revision: Option<u64>,
        values: Map<String, Value>,
    ) -> ant3_plugin_api::Result<DomainRecord> {
        self.database
            .plugin_domain_update(
                &self.plugin_id,
                domain,
                workshop_id,
                id,
                expected_revision,
                &values,
                crate::now(),
            )
            .map_err(|error| error.1)
    }

    fn delete(
        &self,
        domain: &str,
        workshop_id: Option<&str>,
        id: &str,
        expected_revision: Option<u64>,
    ) -> ant3_plugin_api::Result<DomainRecord> {
        self.database
            .plugin_domain_delete(&self.plugin_id, domain, workshop_id, id, expected_revision)
            .map_err(|error| error.1)
    }

    fn query(
        &self,
        domain: &str,
        workshop_id: Option<&str>,
        query: &DomainQuery,
    ) -> ant3_plugin_api::Result<DomainPage> {
        self.database
            .plugin_domain_query(&self.plugin_id, domain, workshop_id, query)
            .map_err(|error| error.1)
    }

    fn transaction(
        &self,
        body: &mut dyn FnMut(&mut dyn DomainTransaction) -> ant3_plugin_api::Result<()>,
    ) -> ant3_plugin_api::Result<()> {
        self.database
            .immediate_transaction(|tx| {
                let mut transaction = ScopedDomainTransaction {
                    conn: tx,
                    plugin_id: &self.plugin_id,
                };
                body(&mut transaction).map_err(|code| fault(400, &code))?;
                Ok(())
            })
            .map_err(|error| error.1)
    }

    fn query_view(
        &self,
        view: &str,
        workshop_id: Option<&str>,
        query: &DomainQuery,
    ) -> ant3_plugin_api::Result<DomainPage> {
        self.database
            .plugin_domain_query_view(&self.plugin_id, view, workshop_id, query)
            .map_err(|error| error.1)
    }
}

struct ScopedDomainTransaction<'a> {
    conn: &'a Connection,
    plugin_id: &'a str,
}

impl DomainTransaction for ScopedDomainTransaction<'_> {
    fn get(
        &mut self,
        domain: &str,
        workshop_id: Option<&str>,
        id: &str,
    ) -> ant3_plugin_api::Result<Option<DomainRecord>> {
        records::get_record(self.conn, self.plugin_id, domain, workshop_id, id)
            .map_err(|error| error.1)
    }

    fn create(
        &mut self,
        domain: &str,
        workshop_id: Option<&str>,
        id: Option<&str>,
        values: Map<String, Value>,
    ) -> ant3_plugin_api::Result<DomainRecord> {
        records::create_record(
            self.conn,
            self.plugin_id,
            domain,
            workshop_id,
            id,
            &values,
            crate::now(),
        )
        .map_err(|error| error.1)
    }

    fn update(
        &mut self,
        domain: &str,
        workshop_id: Option<&str>,
        id: &str,
        expected_revision: Option<u64>,
        values: Map<String, Value>,
    ) -> ant3_plugin_api::Result<DomainRecord> {
        records::update_record(
            self.conn,
            self.plugin_id,
            domain,
            workshop_id,
            id,
            expected_revision,
            &values,
            crate::now(),
        )
        .map_err(|error| error.1)
    }

    fn delete(
        &mut self,
        domain: &str,
        workshop_id: Option<&str>,
        id: &str,
        expected_revision: Option<u64>,
    ) -> ant3_plugin_api::Result<DomainRecord> {
        records::delete_record(
            self.conn,
            self.plugin_id,
            domain,
            workshop_id,
            id,
            expected_revision,
        )
        .map_err(|error| error.1)
    }

    fn query(
        &mut self,
        domain: &str,
        workshop_id: Option<&str>,
        query: &DomainQuery,
    ) -> ant3_plugin_api::Result<DomainPage> {
        records::query_records(self.conn, self.plugin_id, domain, workshop_id, query, None)
            .map_err(|error| error.1)
    }
}

impl Database {
    pub fn plugin_storage(&self, plugin_id: &str) -> Arc<dyn StorageAccess> {
        Arc::new(PluginDomainStorage {
            database: self.clone(),
            plugin_id: plugin_id.to_owned(),
        })
    }
}
