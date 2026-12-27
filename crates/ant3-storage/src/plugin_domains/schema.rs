use crate::error::{PResult, fault};
use ant3_plugin_api::contribution::{
    StorageDomainContribution, StorageDomainField, StorageDomainSchema, StorageFieldType,
    StorageScope, validate_storage_domain,
};
use ant3_plugin_api::identity::valid_name;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

pub const MAX_DOMAINS_PER_PLUGIN: usize = 8;
pub const MAX_TOTAL_DOMAINS: i64 = 256;
pub const MAX_RECORDS_PER_DOMAIN: i64 = 10_000;
pub const MAX_RECORD_BYTES: usize = 32 * 1024;
pub const MAX_DOMAIN_BYTES: i64 = 8 * 1024 * 1024;
pub const DEFAULT_QUERY_LIMIT: usize = 50;
pub const MAX_QUERY_LIMIT: usize = 200;
pub const MAX_QUERY_OFFSET: usize = 1_000_000;
pub const MAX_FILTERS: usize = 16;
pub const MAX_ORDER: usize = 4;
pub const MAX_IN_VALUES: usize = 64;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct StoredDomainShape {
    pub scope: StorageScope,
    pub schema: StorageDomainSchema,
    pub indexes: Vec<String>,
}

#[derive(Clone, Debug)]
pub(crate) struct ValidatedDomain {
    pub plugin_id: String,
    pub name: String,
    pub scope: StorageScope,
    pub schema_version: i64,
    pub shape: StoredDomainShape,
    pub schema_json: String,
    pub schema_hash: String,
    pub table_name: String,
}

pub(crate) struct DomainMigration {
    pub added_fields: Vec<(String, StorageDomainField)>,
    pub added_indexes: Vec<String>,
    pub added_unique: Vec<Vec<String>>,
}

pub(crate) fn validate(
    plugin_id: &str,
    domain: &StorageDomainContribution,
) -> PResult<ValidatedDomain> {
    if !valid_name(plugin_id) {
        return Err(fault(400, "invalid_plugin_id"));
    }
    validate_storage_domain(domain).map_err(|code| fault(400, &code))?;
    let mut indexes = domain.indexes.clone();
    indexes.sort();
    let mut unique = domain.schema.unique.clone();
    unique.sort();
    let mut schema = domain.schema.clone();
    schema.unique = unique;
    let shape = StoredDomainShape {
        scope: domain.scope,
        schema,
        indexes,
    };
    let schema_json = serde_json::to_string(&shape)?;
    let digest = Sha256::digest(schema_json.as_bytes());
    let schema_hash = format!(
        "sha256:{}",
        digest
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>()
    );
    let table_name = domain_table_name(plugin_id, &domain.name);
    if table_name.len() > 180 {
        return Err(fault(400, "storage_domain_name_too_long"));
    }
    Ok(ValidatedDomain {
        plugin_id: plugin_id.to_owned(),
        name: domain.name.clone(),
        scope: domain.scope,
        schema_version: domain.schema_version,
        shape,
        schema_json,
        schema_hash,
        table_name,
    })
}

pub(crate) fn domain_table_name(plugin_id: &str, domain: &str) -> String {
    format!(
        "plugin_{}_{}_records",
        encode_component(plugin_id),
        encode_component(domain)
    )
}

fn encode_component(value: &str) -> String {
    let mut encoded = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_lowercase() || byte.is_ascii_digit() {
            encoded.push(byte as char);
        } else {
            encoded.push('_');
            encoded.push_str(&format!("{byte:02x}"));
        }
    }
    encoded
}

pub(crate) fn quote_ident(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

pub(crate) fn column_type(kind: StorageFieldType) -> &'static str {
    match kind {
        StorageFieldType::Text => "TEXT",
        StorageFieldType::Integer => "INTEGER",
        StorageFieldType::Real => "REAL",
        StorageFieldType::Boolean => "INTEGER",
    }
}

pub(crate) fn value_for_type(field: &StorageDomainField, value: &Value) -> PResult<Value> {
    match field.kind {
        StorageFieldType::Text => {
            let Some(text) = value.as_str() else {
                return Err(fault(400, "invalid_domain_field_value"));
            };
            if text.contains('\0')
                || field
                    .max_length
                    .is_some_and(|limit| text.len() > limit as usize)
            {
                return Err(fault(400, "invalid_domain_field_value"));
            }
            Ok(Value::String(text.to_owned()))
        }
        StorageFieldType::Integer => value
            .as_i64()
            .map(Value::from)
            .ok_or_else(|| fault(400, "invalid_domain_field_value")),
        StorageFieldType::Real => value
            .as_f64()
            .filter(|number| number.is_finite())
            .map(Value::from)
            .ok_or_else(|| fault(400, "invalid_domain_field_value")),
        StorageFieldType::Boolean => value
            .as_bool()
            .map(Value::from)
            .ok_or_else(|| fault(400, "invalid_domain_field_value")),
    }
}

fn quoted_text(text: &str) -> String {
    format!("'{}'", text.replace('\'', "''"))
}

pub(crate) fn sql_literal(field: &StorageDomainField, value: &Value) -> PResult<String> {
    let value = value_for_type(field, value)?;
    match (field.kind, value) {
        (_, Value::String(text)) => Ok(quoted_text(&text)),
        (StorageFieldType::Real, Value::Number(number)) => number
            .as_f64()
            .filter(|value| value.is_finite())
            .map(|value| format!("{value:?}"))
            .ok_or_else(|| fault(400, "invalid_domain_field_value")),
        (_, Value::Number(number)) => Ok(number.to_string()),
        (_, Value::Bool(value)) => Ok(if value { "1" } else { "0" }.into()),
        _ => Err(fault(400, "invalid_domain_field_value")),
    }
}

pub(crate) fn column_definition(name: &str, field: &StorageDomainField) -> PResult<String> {
    let mut definition = format!("{} {}", quote_ident(name), column_type(field.kind));
    if field.required {
        definition.push_str(" NOT NULL");
    }
    if let Some(default) = &field.default {
        definition.push_str(" DEFAULT ");
        definition.push_str(&sql_literal(field, default)?);
    }
    Ok(definition)
}

pub(crate) fn create_table_sql(domain: &ValidatedDomain) -> PResult<String> {
    let mut columns = vec!["\"id\" TEXT PRIMARY KEY NOT NULL".to_owned()];
    if domain.scope == StorageScope::Workshop {
        columns.push("\"workshop_id\" TEXT NOT NULL".to_owned());
    }
    columns.push("\"revision\" INTEGER NOT NULL".to_owned());
    columns.push("\"created_at\" INTEGER NOT NULL".to_owned());
    columns.push("\"updated_at\" INTEGER NOT NULL".to_owned());
    for (name, field) in &domain.shape.schema.fields {
        columns.push(column_definition(name, field)?);
    }
    Ok(format!(
        "CREATE TABLE {} ({})",
        quote_ident(&domain.table_name),
        columns.join(", ")
    ))
}

pub(crate) fn scope_index_name(table: &str) -> String {
    format!("{table}_ix__workshop")
}

pub(crate) fn field_index_name(table: &str, field: &str) -> String {
    format!("{table}_ix_{}", encode_component(field))
}

pub(crate) fn unique_index_name(table: &str, fields: &[String]) -> String {
    format!(
        "{table}_uq_{}",
        fields
            .iter()
            .map(|field| encode_component(field))
            .collect::<Vec<_>>()
            .join("_")
    )
}

pub(crate) fn field_index_sql(table: &str, scope: StorageScope, field: &str) -> String {
    let mut columns = Vec::new();
    if scope == StorageScope::Workshop {
        columns.push("\"workshop_id\"".to_owned());
    }
    columns.push(quote_ident(field));
    format!(
        "CREATE INDEX IF NOT EXISTS {} ON {} ({})",
        quote_ident(&field_index_name(table, field)),
        quote_ident(table),
        columns.join(", ")
    )
}

pub(crate) fn unique_index_sql(table: &str, scope: StorageScope, fields: &[String]) -> String {
    let mut columns = Vec::new();
    if scope == StorageScope::Workshop {
        columns.push("\"workshop_id\"".to_owned());
    }
    columns.extend(fields.iter().map(|field| quote_ident(field)));
    format!(
        "CREATE UNIQUE INDEX IF NOT EXISTS {} ON {} ({})",
        quote_ident(&unique_index_name(table, fields)),
        quote_ident(table),
        columns.join(", ")
    )
}

pub(crate) fn scope_index_sql(table: &str) -> String {
    format!(
        "CREATE INDEX IF NOT EXISTS {} ON {} (\"workshop_id\")",
        quote_ident(&scope_index_name(table)),
        quote_ident(table)
    )
}

pub(crate) fn initial_ddl(domain: &ValidatedDomain) -> PResult<Vec<String>> {
    let mut statements = vec![create_table_sql(domain)?];
    if domain.scope == StorageScope::Workshop {
        statements.push(scope_index_sql(&domain.table_name));
    }
    for field in &domain.shape.indexes {
        statements.push(field_index_sql(&domain.table_name, domain.scope, field));
    }
    for fields in &domain.shape.schema.unique {
        statements.push(unique_index_sql(&domain.table_name, domain.scope, fields));
    }
    Ok(statements)
}

pub(crate) fn migration_plan(
    old: &StoredDomainShape,
    new: &ValidatedDomain,
) -> PResult<DomainMigration> {
    if old.scope != new.shape.scope {
        return Err(fault(409, "domain_scope_change_unsupported"));
    }
    for (name, old_field) in &old.schema.fields {
        match new.shape.schema.fields.get(name) {
            Some(new_field) if new_field == old_field => {}
            _ => return Err(fault(409, "domain_migration_unsupported")),
        }
    }
    if old
        .schema
        .unique
        .iter()
        .any(|constraint| !new.shape.schema.unique.contains(constraint))
        || old
            .indexes
            .iter()
            .any(|index| !new.shape.indexes.contains(index))
    {
        return Err(fault(409, "domain_migration_unsupported"));
    }
    let mut added_fields = Vec::new();
    for (name, field) in &new.shape.schema.fields {
        if !old.schema.fields.contains_key(name) {
            if field.required && field.default.is_none() {
                return Err(fault(409, "domain_migration_requires_default"));
            }
            added_fields.push((name.clone(), field.clone()));
        }
    }
    let added_indexes = new
        .shape
        .indexes
        .iter()
        .filter(|index| !old.indexes.contains(index))
        .cloned()
        .collect();
    let added_unique = new
        .shape
        .schema
        .unique
        .iter()
        .filter(|constraint| !old.schema.unique.contains(constraint))
        .cloned()
        .collect();
    Ok(DomainMigration {
        added_fields,
        added_indexes,
        added_unique,
    })
}

pub(crate) fn alter_add_column_sql(
    table: &str,
    name: &str,
    field: &StorageDomainField,
) -> PResult<String> {
    Ok(format!(
        "ALTER TABLE {} ADD COLUMN {}",
        quote_ident(table),
        column_definition(name, field)?
    ))
}
