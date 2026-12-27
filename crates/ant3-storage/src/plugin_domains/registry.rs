use super::records;
use super::schema::{
    self, MAX_DOMAINS_PER_PLUGIN, MAX_TOTAL_DOMAINS, ValidatedDomain, alter_add_column_sql,
    field_index_sql, initial_ddl, quote_ident, unique_index_sql,
};
use super::{DomainInfo, DomainUninstallResult};
use crate::Database;
use crate::error::{PResult, fault};
use ant3_plugin_api::contribution::{StorageDomainContribution, StorageScope};
use ant3_plugin_api::identity::valid_name;
use rusqlite::{Connection, OptionalExtension, params};
use std::collections::BTreeSet;

type RawDomainRow = (
    String,
    String,
    String,
    String,
    i64,
    String,
    String,
    i64,
    i64,
    i64,
    i64,
);

#[derive(Clone, Debug)]
pub(crate) struct DomainRow {
    pub plugin_id: String,
    pub domain: String,
    pub table_name: String,
    pub scope: StorageScope,
    pub schema_version: i64,
    pub schema_hash: String,
    pub schema_json: String,
    pub record_count: i64,
    pub data_bytes: i64,
    pub created_at: i64,
    pub updated_at: i64,
}

pub(crate) fn scope_name(scope: StorageScope) -> &'static str {
    match scope {
        StorageScope::Device => "device",
        StorageScope::Workshop => "workshop",
        StorageScope::Workspace => "workspace",
    }
}

pub(crate) fn parse_scope(scope: &str) -> PResult<StorageScope> {
    match scope {
        "device" => Ok(StorageScope::Device),
        "workshop" => Ok(StorageScope::Workshop),
        _ => Err(fault(500, "stored_domain_schema_invalid")),
    }
}

fn decode_row(row: RawDomainRow) -> PResult<DomainRow> {
    let (
        plugin_id,
        domain,
        table_name,
        scope,
        schema_version,
        schema_hash,
        schema_json,
        record_count,
        data_bytes,
        created_at,
        updated_at,
    ) = row;
    Ok(DomainRow {
        plugin_id,
        domain,
        table_name,
        scope: parse_scope(&scope)?,
        schema_version,
        schema_hash,
        schema_json,
        record_count,
        data_bytes,
        created_at,
        updated_at,
    })
}

fn row_tuple(row: &rusqlite::Row<'_>) -> rusqlite::Result<RawDomainRow> {
    Ok((
        row.get(0)?,
        row.get(1)?,
        row.get(2)?,
        row.get(3)?,
        row.get(4)?,
        row.get(5)?,
        row.get(6)?,
        row.get(7)?,
        row.get(8)?,
        row.get(9)?,
        row.get(10)?,
    ))
}

pub(crate) fn load_domain(
    conn: &Connection,
    plugin_id: &str,
    domain: &str,
) -> PResult<Option<DomainRow>> {
    let row = conn
        .query_row(
            "SELECT plugin_id, domain, table_name, scope, schema_version, schema_hash,
                    schema_json, record_count, data_bytes, created_at, updated_at
             FROM plugin_domain_registry WHERE plugin_id=? AND domain=?",
            params![plugin_id, domain],
            row_tuple,
        )
        .optional()?;
    row.map(decode_row).transpose()
}

pub(crate) fn parse_shape(row: &DomainRow) -> PResult<schema::StoredDomainShape> {
    serde_json::from_str(&row.schema_json).map_err(|_| fault(500, "stored_domain_schema_invalid"))
}

fn info(row: DomainRow) -> DomainInfo {
    DomainInfo {
        plugin_id: row.plugin_id,
        domain: row.domain,
        scope: row.scope,
        schema_version: row.schema_version,
        schema_hash: row.schema_hash,
        table_name: row.table_name,
        record_count: row.record_count,
        data_bytes: row.data_bytes,
        created_at: row.created_at,
        updated_at: row.updated_at,
    }
}

fn sync_one(conn: &Connection, domain: &ValidatedDomain, at: i64) -> PResult<()> {
    let existing = load_domain(conn, &domain.plugin_id, &domain.name)?;
    let Some(row) = existing else {
        let total: i64 =
            conn.query_row("SELECT COUNT(*) FROM plugin_domain_registry", [], |row| {
                row.get(0)
            })?;
        if total >= MAX_TOTAL_DOMAINS {
            return Err(fault(409, "storage_domain_total_limit"));
        }
        let plugin_count: i64 = conn.query_row(
            "SELECT COUNT(*) FROM plugin_domain_registry WHERE plugin_id = ?",
            [&domain.plugin_id],
            |row| row.get(0),
        )?;
        if plugin_count >= MAX_DOMAINS_PER_PLUGIN as i64 {
            return Err(fault(409, "storage_domain_count_exceeded"));
        }
        let collision: bool = conn.query_row(
            "SELECT EXISTS(
                SELECT 1 FROM sqlite_schema
                WHERE name=?1 AND type IN ('table', 'index')
             )",
            [&domain.table_name],
            |row| row.get(0),
        )?;
        if collision {
            return Err(fault(409, "domain_table_conflict"));
        }
        for statement in initial_ddl(domain)? {
            conn.execute(&statement, []).map_err(records::sql_error)?;
        }
        conn.execute(
            "INSERT INTO plugin_domain_registry(
                plugin_id, domain, table_name, scope, schema_version, schema_hash,
                schema_json, record_count, data_bytes, created_at, updated_at
             ) VALUES(?,?,?,?,?,?,?,0,0,?,?)",
            params![
                domain.plugin_id,
                domain.name,
                domain.table_name,
                scope_name(domain.scope),
                domain.schema_version,
                domain.schema_hash,
                domain.schema_json,
                at,
                at
            ],
        )?;
        return Ok(());
    };
    if row.table_name != domain.table_name {
        return Err(fault(409, "domain_table_conflict"));
    }
    let old_shape = parse_shape(&row)?;
    if row.schema_version > domain.schema_version {
        return Err(fault(409, "domain_schema_downgrade"));
    }
    if row.schema_version == domain.schema_version {
        if row.schema_hash != domain.schema_hash {
            return Err(fault(409, "domain_schema_conflict"));
        }
        return Ok(());
    }
    let plan = schema::migration_plan(&old_shape, domain)?;
    for (name, field) in &plan.added_fields {
        conn.execute(&alter_add_column_sql(&domain.table_name, name, field)?, [])
            .map_err(records::sql_error)?;
    }
    for field in &plan.added_indexes {
        conn.execute(
            &field_index_sql(&domain.table_name, domain.scope, field),
            [],
        )
        .map_err(records::sql_error)?;
    }
    for constraint in &plan.added_unique {
        conn.execute(
            &unique_index_sql(&domain.table_name, domain.scope, constraint),
            [],
        )
        .map_err(records::sql_error)?;
    }
    conn.execute(
        "UPDATE plugin_domain_registry
         SET schema_version=?, schema_hash=?, schema_json=?, updated_at=?
         WHERE plugin_id=? AND domain=?",
        params![
            domain.schema_version,
            domain.schema_hash,
            domain.schema_json,
            at,
            domain.plugin_id,
            domain.name
        ],
    )?;
    records::recompute_usage(
        conn,
        &domain.plugin_id,
        &domain.name,
        &domain.table_name,
        &domain.shape,
    )?;
    Ok(())
}

impl Database {
    pub fn sync_plugin_domains(
        &self,
        plugin_id: &str,
        domains: &[StorageDomainContribution],
        at: i64,
    ) -> PResult<Vec<DomainInfo>> {
        if !valid_name(plugin_id) {
            return Err(fault(400, "invalid_plugin_id"));
        }
        if domains.len() > MAX_DOMAINS_PER_PLUGIN {
            return Err(fault(400, "storage_domain_count_exceeded"));
        }
        let mut names = BTreeSet::new();
        let mut validated = Vec::with_capacity(domains.len());
        for domain in domains {
            if !names.insert(domain.name.clone()) {
                return Err(fault(400, "duplicate_storage_domain"));
            }
            validated.push(schema::validate(plugin_id, domain)?);
        }
        self.immediate_transaction(|tx| {
            let conn: &Connection = tx;
            for domain in &validated {
                sync_one(conn, domain, at)?;
            }
            let mut result = Vec::with_capacity(validated.len());
            for domain in &validated {
                let row = load_domain(conn, plugin_id, &domain.name)?
                    .ok_or_else(|| fault(500, "domain_registry_missing"))?;
                result.push(info(row));
            }
            Ok(result)
        })
    }

    pub fn plugin_domains(&self, plugin_id: &str) -> PResult<Vec<DomainInfo>> {
        let connection = self.lock()?;
        let mut statement = connection.prepare(
            "SELECT plugin_id, domain, table_name, scope, schema_version, schema_hash,
                    schema_json, record_count, data_bytes, created_at, updated_at
             FROM plugin_domain_registry WHERE plugin_id=? ORDER BY domain",
        )?;
        let rows = statement.query_map([plugin_id], row_tuple)?;
        let mut result = Vec::new();
        for row in rows {
            result.push(info(decode_row(row?)?));
        }
        Ok(result)
    }

    pub fn uninstall_plugin_domain(
        &self,
        plugin_id: &str,
        domain: &str,
        cleanup: bool,
    ) -> PResult<DomainUninstallResult> {
        if !valid_name(plugin_id) || !valid_name(domain) {
            return Err(fault(400, "invalid_domain_input"));
        }
        self.immediate_transaction(|tx| {
            let conn: &Connection = tx;
            let row = load_domain(conn, plugin_id, domain)?
                .ok_or_else(|| fault(404, "plugin_domain_not_found"))?;
            if !cleanup {
                return Ok(DomainUninstallResult {
                    plugin_id: row.plugin_id,
                    domain: row.domain,
                    table_name: row.table_name,
                    cleanup: false,
                    retained: true,
                    dropped_records: 0,
                    dropped_bytes: 0,
                });
            }
            conn.execute(
                "DELETE FROM plugin_domain_views WHERE owner_plugin_id=? AND domain=?",
                params![plugin_id, domain],
            )?;
            conn.execute(
                &format!("DROP TABLE IF EXISTS {}", quote_ident(&row.table_name)),
                [],
            )?;
            conn.execute(
                "DELETE FROM plugin_domain_registry WHERE plugin_id=? AND domain=?",
                params![plugin_id, domain],
            )?;
            Ok(DomainUninstallResult {
                plugin_id: row.plugin_id,
                domain: row.domain,
                table_name: row.table_name,
                cleanup: true,
                retained: false,
                dropped_records: row.record_count,
                dropped_bytes: row.data_bytes,
            })
        })
    }

    pub fn approve_domain_read_view(
        &self,
        owner_plugin_id: &str,
        domain: &str,
        reader_plugin_id: &str,
        view_name: &str,
        columns: &[String],
        at: i64,
    ) -> PResult<()> {
        if !valid_name(owner_plugin_id)
            || !valid_name(domain)
            || !valid_name(reader_plugin_id)
            || !valid_name(view_name)
            || columns.is_empty()
            || columns.len() > 32
        {
            return Err(fault(400, "invalid_domain_view"));
        }
        let mut seen = BTreeSet::new();
        if columns.iter().any(|column| !seen.insert(column.as_str())) {
            return Err(fault(400, "invalid_domain_view"));
        }
        let connection = self.lock()?;
        let row = load_domain(&connection, owner_plugin_id, domain)?
            .ok_or_else(|| fault(404, "plugin_domain_not_found"))?;
        let shape = parse_shape(&row)?;
        if columns
            .iter()
            .any(|column| !shape.schema.fields.contains_key(column))
        {
            return Err(fault(400, "invalid_domain_view"));
        }
        let columns_json = serde_json::to_string(columns)?;
        connection.execute(
            "INSERT INTO plugin_domain_views(
                reader_plugin_id, view_name, owner_plugin_id, domain, columns_json, created_at
             ) VALUES(?,?,?,?,?,?)
             ON CONFLICT(reader_plugin_id, view_name) DO UPDATE SET
                owner_plugin_id=excluded.owner_plugin_id,
                domain=excluded.domain,
                columns_json=excluded.columns_json,
                created_at=excluded.created_at",
            params![
                reader_plugin_id,
                view_name,
                owner_plugin_id,
                domain,
                columns_json,
                at
            ],
        )?;
        Ok(())
    }

    pub fn revoke_domain_read_view(
        &self,
        owner_plugin_id: &str,
        domain: &str,
        reader_plugin_id: &str,
        view_name: &str,
    ) -> PResult<bool> {
        if !valid_name(owner_plugin_id)
            || !valid_name(domain)
            || !valid_name(reader_plugin_id)
            || !valid_name(view_name)
        {
            return Err(fault(400, "invalid_domain_view"));
        }
        Ok(self.lock()?.execute(
            "DELETE FROM plugin_domain_views
             WHERE owner_plugin_id=? AND domain=?
               AND reader_plugin_id=? AND view_name=?",
            params![owner_plugin_id, domain, reader_plugin_id, view_name],
        )? > 0)
    }
}
