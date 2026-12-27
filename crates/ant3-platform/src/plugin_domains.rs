//! Platform facade and lifecycle for manifest-declared plugin storage domains.
use crate::builtin_manifests::builtin_registry;
use crate::store::Store;
use ant3_plugin_api::identity::valid_name;
use ant3_plugin_api::storage::{DomainPage, DomainQuery, DomainRecord, StorageAccess};
use ant3_storage::error::{PResult, fault};
use ant3_storage::now;
use ant3_storage::plugin_domains::{
    DomainInfo, DomainUninstallResult, MAX_DOMAIN_BYTES, MAX_RECORD_BYTES, MAX_RECORDS_PER_DOMAIN,
};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::sync::Arc;

impl Store {
    pub fn sync_builtin_plugin_domains(&self) -> PResult<()> {
        let registry = builtin_registry()?;
        for manifest in registry.manifests() {
            if !manifest.contributions.storage_domains.is_empty() {
                self.database().sync_plugin_domains(
                    &manifest.id,
                    &manifest.contributions.storage_domains,
                    now(),
                )?;
            }
        }
        Ok(())
    }

    pub fn plugin_domain_access(&self, plugin_id: &str) -> Arc<dyn StorageAccess> {
        self.database().plugin_storage(plugin_id)
    }

    pub fn plugin_domains_view(&self, plugin_id: &str) -> PResult<Value> {
        if !valid_name(plugin_id) {
            return Err(fault(400, "invalid_plugin_id"));
        }
        let registry = builtin_registry()?;
        let manifest = registry.manifest(plugin_id);
        let declared: BTreeSet<String> = manifest
            .map(|manifest| {
                manifest
                    .contributions
                    .storage_domains
                    .iter()
                    .map(|domain| domain.name.clone())
                    .collect()
            })
            .unwrap_or_default();
        let rows = self.database().plugin_domains(plugin_id)?;
        if manifest.is_none() && rows.is_empty() {
            return Err(fault(404, "plugin_not_found"));
        }
        let domains = rows
            .iter()
            .map(|row| domain_info_view(row, &declared))
            .collect::<Vec<_>>();
        Ok(json!({
            "plugin_id": plugin_id,
            "declared": declared,
            "domains": domains,
            "limits": {
                "max_domains_per_plugin": ant3_storage::plugin_domains::MAX_DOMAINS_PER_PLUGIN,
                "max_records_per_domain": MAX_RECORDS_PER_DOMAIN,
                "max_record_bytes": MAX_RECORD_BYTES,
                "max_domain_bytes": MAX_DOMAIN_BYTES,
            },
        }))
    }

    pub fn uninstall_plugin_domain(
        &self,
        plugin_id: &str,
        domain: &str,
        cleanup: bool,
    ) -> PResult<Value> {
        if !valid_name(plugin_id) || !valid_name(domain) {
            return Err(fault(400, "invalid_domain_input"));
        }
        let registry = builtin_registry()?;
        if registry.manifest(plugin_id).is_some() && self.plugin_enabled(plugin_id)? {
            return Err(fault(409, "plugin_enabled"));
        }
        let result: DomainUninstallResult = self
            .database()
            .uninstall_plugin_domain(plugin_id, domain, cleanup)?;
        Ok(serde_json::to_value(result)?)
    }

    pub fn plugin_domain_get(
        &self,
        plugin_id: &str,
        domain: &str,
        workshop_id: Option<&str>,
        id: &str,
    ) -> PResult<Option<DomainRecord>> {
        self.database()
            .plugin_domain_get(plugin_id, domain, workshop_id, id)
    }

    pub fn plugin_domain_create(
        &self,
        plugin_id: &str,
        domain: &str,
        workshop_id: Option<&str>,
        id: Option<&str>,
        values: &serde_json::Map<String, Value>,
    ) -> PResult<DomainRecord> {
        self.database()
            .plugin_domain_create(plugin_id, domain, workshop_id, id, values, now())
    }

    pub fn plugin_domain_update(
        &self,
        plugin_id: &str,
        domain: &str,
        workshop_id: Option<&str>,
        id: &str,
        expected_revision: Option<u64>,
        values: &serde_json::Map<String, Value>,
    ) -> PResult<DomainRecord> {
        self.database().plugin_domain_update(
            plugin_id,
            domain,
            workshop_id,
            id,
            expected_revision,
            values,
            now(),
        )
    }

    pub fn plugin_domain_delete(
        &self,
        plugin_id: &str,
        domain: &str,
        workshop_id: Option<&str>,
        id: &str,
        expected_revision: Option<u64>,
    ) -> PResult<DomainRecord> {
        self.database()
            .plugin_domain_delete(plugin_id, domain, workshop_id, id, expected_revision)
    }

    pub fn plugin_domain_query(
        &self,
        plugin_id: &str,
        domain: &str,
        workshop_id: Option<&str>,
        query: &DomainQuery,
    ) -> PResult<DomainPage> {
        self.database()
            .plugin_domain_query(plugin_id, domain, workshop_id, query)
    }

    pub fn approve_plugin_domain_view(
        &self,
        owner_plugin_id: &str,
        domain: &str,
        reader_plugin_id: &str,
        view_name: &str,
        columns: &[String],
    ) -> PResult<Value> {
        self.database().approve_domain_read_view(
            owner_plugin_id,
            domain,
            reader_plugin_id,
            view_name,
            columns,
            now(),
        )?;
        Ok(json!({
            "approved": true,
            "owner_plugin_id": owner_plugin_id,
            "domain": domain,
            "reader_plugin_id": reader_plugin_id,
            "view": view_name,
            "columns": columns,
        }))
    }

    pub fn revoke_plugin_domain_view(
        &self,
        owner_plugin_id: &str,
        domain: &str,
        reader_plugin_id: &str,
        view_name: &str,
    ) -> PResult<Value> {
        let revoked = self.database().revoke_domain_read_view(
            owner_plugin_id,
            domain,
            reader_plugin_id,
            view_name,
        )?;
        Ok(json!({
            "revoked": revoked,
            "owner_plugin_id": owner_plugin_id,
            "domain": domain,
            "reader_plugin_id": reader_plugin_id,
            "view": view_name,
        }))
    }
}

fn domain_info_view(info: &DomainInfo, declared: &BTreeSet<String>) -> Value {
    json!({
        "plugin_id": info.plugin_id,
        "domain": info.domain,
        "table_name": info.table_name,
        "scope": info.scope,
        "schema_version": info.schema_version,
        "schema_hash": info.schema_hash,
        "record_count": info.record_count,
        "data_bytes": info.data_bytes,
        "created_at": info.created_at,
        "updated_at": info.updated_at,
        "declared": declared.contains(&info.domain),
    })
}
