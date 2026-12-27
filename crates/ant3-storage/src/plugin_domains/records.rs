use super::registry::{self, DomainRow};
use super::schema::{
    DEFAULT_QUERY_LIMIT, MAX_DOMAIN_BYTES, MAX_FILTERS, MAX_IN_VALUES, MAX_ORDER, MAX_QUERY_LIMIT,
    MAX_QUERY_OFFSET, MAX_RECORD_BYTES, MAX_RECORDS_PER_DOMAIN, StoredDomainShape, quote_ident,
    value_for_type,
};
use crate::Database;
use crate::error::{Fault, PResult, fault};
use ant3_plugin_api::contribution::{StorageFieldType, StorageScope};
use ant3_plugin_api::identity::valid_name;
use ant3_plugin_api::storage::{DomainFilterOp, DomainPage, DomainQuery, DomainRecord};
use rusqlite::{Connection, OptionalExtension, params, params_from_iter, types::Value as SqlValue};
use serde_json::{Map, Value};

struct TableContext {
    row: DomainRow,
    shape: StoredDomainShape,
}

impl TableContext {
    fn table(&self) -> String {
        quote_ident(&self.row.table_name)
    }
}

pub(crate) fn sql_error(error: rusqlite::Error) -> Fault {
    if let rusqlite::Error::SqliteFailure(info, _) = &error
        && info.code == rusqlite::ErrorCode::ConstraintViolation
    {
        let code = match info.extended_code {
            2067 => "domain_unique_conflict",
            1555 => "domain_record_exists",
            1299 => "domain_field_required",
            _ => "domain_constraint_violation",
        };
        return fault(409, code);
    }
    Fault::from(error)
}

fn load_table(conn: &Connection, plugin_id: &str, domain: &str) -> PResult<TableContext> {
    let row = registry::load_domain(conn, plugin_id, domain)?
        .ok_or_else(|| fault(404, "plugin_domain_not_found"))?;
    let shape = registry::parse_shape(&row)?;
    Ok(TableContext { row, shape })
}

fn normalize_workshop(scope: StorageScope, workshop_id: Option<&str>) -> PResult<Option<String>> {
    match scope {
        StorageScope::Device => {
            if workshop_id.is_some() {
                return Err(fault(400, "domain_scope_mismatch"));
            }
            Ok(None)
        }
        StorageScope::Workshop => {
            let id = workshop_id.ok_or_else(|| fault(400, "domain_workshop_required"))?;
            if !valid_name(id) {
                return Err(fault(400, "invalid_domain_workshop"));
            }
            Ok(Some(id.to_owned()))
        }
        StorageScope::Workspace => Err(fault(400, "storage_domain_scope_unsupported")),
    }
}

fn record_bytes(values: &Map<String, Value>) -> PResult<usize> {
    Ok(serde_json::to_string(values)?.len())
}

fn normalize_create(
    shape: &StoredDomainShape,
    input: &Map<String, Value>,
) -> PResult<Map<String, Value>> {
    for key in input.keys() {
        if !shape.schema.fields.contains_key(key) {
            return Err(fault(400, "domain_field_unknown"));
        }
    }
    let mut values = Map::new();
    for (name, field) in &shape.schema.fields {
        let value = match input.get(name) {
            None => {
                if let Some(default) = &field.default {
                    value_for_type(field, default)?
                } else if field.required {
                    return Err(fault(400, "domain_field_required"));
                } else {
                    Value::Null
                }
            }
            Some(Value::Null) if field.required => {
                return Err(fault(400, "domain_field_required"));
            }
            Some(value) if value.is_null() => Value::Null,
            Some(value) => value_for_type(field, value)?,
        };
        values.insert(name.clone(), value);
    }
    Ok(values)
}

fn normalize_update(
    shape: &StoredDomainShape,
    existing: &Map<String, Value>,
    input: &Map<String, Value>,
) -> PResult<Map<String, Value>> {
    for key in input.keys() {
        if !shape.schema.fields.contains_key(key) {
            return Err(fault(400, "domain_field_unknown"));
        }
    }
    let mut values = existing.clone();
    for (name, raw) in input {
        let field = &shape.schema.fields[name];
        let value = if raw.is_null() {
            if field.required {
                return Err(fault(400, "domain_field_required"));
            }
            Value::Null
        } else {
            value_for_type(field, raw)?
        };
        values.insert(name.clone(), value);
    }
    Ok(values)
}

fn to_sql(
    field: &ant3_plugin_api::contribution::StorageDomainField,
    value: &Value,
) -> PResult<SqlValue> {
    match value {
        Value::Null => Ok(SqlValue::Null),
        Value::String(text) => {
            if field.kind != StorageFieldType::Text || text.contains('\0') {
                return Err(fault(400, "invalid_domain_field_value"));
            }
            Ok(SqlValue::Text(text.clone()))
        }
        Value::Bool(value) => {
            if field.kind != StorageFieldType::Boolean {
                return Err(fault(400, "invalid_domain_field_value"));
            }
            Ok(SqlValue::Integer(i64::from(*value)))
        }
        Value::Number(number) => match field.kind {
            StorageFieldType::Integer => number
                .as_i64()
                .map(SqlValue::Integer)
                .ok_or_else(|| fault(400, "invalid_domain_field_value")),
            StorageFieldType::Real => number
                .as_f64()
                .filter(|number| number.is_finite())
                .map(SqlValue::Real)
                .ok_or_else(|| fault(400, "invalid_domain_field_value")),
            _ => Err(fault(400, "invalid_domain_field_value")),
        },
        _ => Err(fault(400, "invalid_domain_field_value")),
    }
}

fn select_columns(shape: &StoredDomainShape, fields: &[String]) -> String {
    let mut columns = vec!["\"id\"".to_owned()];
    if shape.scope == StorageScope::Workshop {
        columns.push("\"workshop_id\"".to_owned());
    }
    columns.extend(
        ["\"revision\"", "\"created_at\"", "\"updated_at\""]
            .iter()
            .map(|value| (*value).to_owned()),
    );
    columns.extend(fields.iter().map(|field| quote_ident(field)));
    columns.join(", ")
}

fn all_fields(shape: &StoredDomainShape) -> Vec<String> {
    shape.schema.fields.keys().cloned().collect()
}

fn read_record_projected(
    row: &rusqlite::Row<'_>,
    shape: &StoredDomainShape,
    fields: &[String],
) -> rusqlite::Result<DomainRecord> {
    let mut index = 0;
    let id: String = row.get(index)?;
    index += 1;
    let workshop_id = if shape.scope == StorageScope::Workshop {
        let value: String = row.get(index)?;
        index += 1;
        Some(value)
    } else {
        None
    };
    let revision: i64 = row.get(index)?;
    index += 1;
    let created_at: i64 = row.get(index)?;
    index += 1;
    let updated_at: i64 = row.get(index)?;
    index += 1;
    let mut values = Map::new();
    for name in fields {
        let field = shape
            .schema
            .fields
            .get(name)
            .ok_or_else(|| rusqlite::Error::InvalidColumnName(name.clone()))?;
        let value = match field.kind {
            StorageFieldType::Text => row
                .get::<_, Option<String>>(index)?
                .map(Value::String)
                .unwrap_or(Value::Null),
            StorageFieldType::Integer => row
                .get::<_, Option<i64>>(index)?
                .map(Value::from)
                .unwrap_or(Value::Null),
            StorageFieldType::Real => row
                .get::<_, Option<f64>>(index)?
                .map(Value::from)
                .unwrap_or(Value::Null),
            StorageFieldType::Boolean => row
                .get::<_, Option<i64>>(index)?
                .map(|value| Value::Bool(value != 0))
                .unwrap_or(Value::Null),
        };
        values.insert(name.clone(), value);
        index += 1;
    }
    Ok(DomainRecord {
        id,
        workshop_id,
        values,
        revision: revision.max(0) as u64,
        created_at,
        updated_at,
    })
}

fn fetch_record(
    conn: &Connection,
    table: &TableContext,
    workshop_id: Option<&str>,
    id: &str,
) -> PResult<Option<DomainRecord>> {
    let fields = all_fields(&table.shape);
    let mut sql = format!(
        "SELECT {} FROM {} WHERE \"id\" = ?",
        select_columns(&table.shape, &fields),
        table.table()
    );
    let mut params_vec = vec![SqlValue::Text(id.to_owned())];
    if let Some(workshop) = workshop_id {
        sql.push_str(" AND \"workshop_id\" = ?");
        params_vec.push(SqlValue::Text(workshop.to_owned()));
    }
    let mut statement = conn.prepare(&sql)?;
    Ok(statement
        .query_row(params_from_iter(params_vec.iter()), |row| {
            read_record_projected(row, &table.shape, &fields)
        })
        .optional()?)
}

pub(crate) fn get_record(
    conn: &Connection,
    plugin_id: &str,
    domain: &str,
    workshop_id: Option<&str>,
    id: &str,
) -> PResult<Option<DomainRecord>> {
    let table = load_table(conn, plugin_id, domain)?;
    let workshop = normalize_workshop(table.shape.scope, workshop_id)?;
    if !valid_name(id) {
        return Err(fault(400, "invalid_domain_record_id"));
    }
    fetch_record(conn, &table, workshop.as_deref(), id)
}

pub(crate) fn create_record(
    conn: &Connection,
    plugin_id: &str,
    domain: &str,
    workshop_id: Option<&str>,
    id: Option<&str>,
    input: &Map<String, Value>,
    at: i64,
) -> PResult<DomainRecord> {
    let table = load_table(conn, plugin_id, domain)?;
    let workshop = normalize_workshop(table.shape.scope, workshop_id)?;
    let values = normalize_create(&table.shape, input)?;
    let id = match id {
        Some(id) if valid_name(id) => id.to_owned(),
        Some(_) => return Err(fault(400, "invalid_domain_record_id")),
        None => uuid::Uuid::new_v4().simple().to_string(),
    };
    let bytes = record_bytes(&values)?;
    if bytes > MAX_RECORD_BYTES
        || table.row.record_count >= MAX_RECORDS_PER_DOMAIN
        || table.row.data_bytes + bytes as i64 > MAX_DOMAIN_BYTES
    {
        return Err(fault(409, "domain_quota_exceeded"));
    }
    let mut columns = vec!["\"id\"".to_owned()];
    let mut params_vec = vec![SqlValue::Text(id.clone())];
    if let Some(workshop) = &workshop {
        columns.push("\"workshop_id\"".to_owned());
        params_vec.push(SqlValue::Text(workshop.clone()));
    }
    columns.extend(
        ["\"revision\"", "\"created_at\"", "\"updated_at\""]
            .iter()
            .map(|value| (*value).to_owned()),
    );
    params_vec.extend([
        SqlValue::Integer(1),
        SqlValue::Integer(at),
        SqlValue::Integer(at),
    ]);
    for (name, field) in &table.shape.schema.fields {
        columns.push(quote_ident(name));
        params_vec.push(to_sql(field, &values[name])?);
    }
    let placeholders = vec!["?"; columns.len()].join(", ");
    conn.execute(
        &format!(
            "INSERT INTO {} ({}) VALUES ({placeholders})",
            table.table(),
            columns.join(", ")
        ),
        params_from_iter(params_vec.iter()),
    )
    .map_err(sql_error)?;
    conn.execute(
        "UPDATE plugin_domain_registry
         SET record_count = record_count + 1, data_bytes = data_bytes + ?
         WHERE plugin_id = ? AND domain = ?",
        params![bytes as i64, plugin_id, domain],
    )?;
    Ok(DomainRecord {
        id,
        workshop_id: workshop,
        values,
        revision: 1,
        created_at: at,
        updated_at: at,
    })
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn update_record(
    conn: &Connection,
    plugin_id: &str,
    domain: &str,
    workshop_id: Option<&str>,
    id: &str,
    expected_revision: Option<u64>,
    input: &Map<String, Value>,
    at: i64,
) -> PResult<DomainRecord> {
    let table = load_table(conn, plugin_id, domain)?;
    let workshop = normalize_workshop(table.shape.scope, workshop_id)?;
    if !valid_name(id) {
        return Err(fault(400, "invalid_domain_record_id"));
    }
    let existing = fetch_record(conn, &table, workshop.as_deref(), id)?
        .ok_or_else(|| fault(404, "domain_record_not_found"))?;
    if expected_revision.is_some_and(|expected| expected != existing.revision) {
        return Err(fault(409, "domain_revision_conflict"));
    }
    let values = normalize_update(&table.shape, &existing.values, input)?;
    let old_bytes = record_bytes(&existing.values)? as i64;
    let new_bytes = record_bytes(&values)? as i64;
    if new_bytes as usize > MAX_RECORD_BYTES
        || table.row.data_bytes - old_bytes + new_bytes > MAX_DOMAIN_BYTES
    {
        return Err(fault(409, "domain_quota_exceeded"));
    }
    let mut assignments = Vec::new();
    let mut params_vec = Vec::new();
    for (name, field) in &table.shape.schema.fields {
        assignments.push(format!("{} = ?", quote_ident(name)));
        params_vec.push(to_sql(field, &values[name])?);
    }
    assignments.push("\"revision\" = \"revision\" + 1".to_owned());
    assignments.push("\"updated_at\" = ?".to_owned());
    params_vec.push(SqlValue::Integer(at));
    params_vec.push(SqlValue::Text(id.to_owned()));
    let mut sql = format!(
        "UPDATE {} SET {} WHERE \"id\" = ?",
        table.table(),
        assignments.join(", ")
    );
    if let Some(workshop) = &workshop {
        sql.push_str(" AND \"workshop_id\" = ?");
        params_vec.push(SqlValue::Text(workshop.clone()));
    }
    conn.execute(&sql, params_from_iter(params_vec.iter()))
        .map_err(sql_error)?;
    let delta = new_bytes - old_bytes;
    conn.execute(
        "UPDATE plugin_domain_registry
         SET data_bytes = CASE WHEN data_bytes + ? < 0 THEN 0 ELSE data_bytes + ? END
         WHERE plugin_id = ? AND domain = ?",
        params![delta, delta, plugin_id, domain],
    )?;
    Ok(DomainRecord {
        id: existing.id,
        workshop_id: existing.workshop_id,
        values,
        revision: existing.revision + 1,
        created_at: existing.created_at,
        updated_at: at,
    })
}

pub(crate) fn delete_record(
    conn: &Connection,
    plugin_id: &str,
    domain: &str,
    workshop_id: Option<&str>,
    id: &str,
    expected_revision: Option<u64>,
) -> PResult<DomainRecord> {
    let table = load_table(conn, plugin_id, domain)?;
    let workshop = normalize_workshop(table.shape.scope, workshop_id)?;
    if !valid_name(id) {
        return Err(fault(400, "invalid_domain_record_id"));
    }
    let existing = fetch_record(conn, &table, workshop.as_deref(), id)?
        .ok_or_else(|| fault(404, "domain_record_not_found"))?;
    if expected_revision.is_some_and(|expected| expected != existing.revision) {
        return Err(fault(409, "domain_revision_conflict"));
    }
    let mut sql = format!("DELETE FROM {} WHERE \"id\" = ?", table.table());
    let mut params_vec = vec![SqlValue::Text(id.to_owned())];
    if let Some(workshop) = &workshop {
        sql.push_str(" AND \"workshop_id\" = ?");
        params_vec.push(SqlValue::Text(workshop.clone()));
    }
    conn.execute(&sql, params_from_iter(params_vec.iter()))
        .map_err(sql_error)?;
    let bytes = record_bytes(&existing.values)? as i64;
    conn.execute(
        "UPDATE plugin_domain_registry
         SET record_count = CASE WHEN record_count > 0 THEN record_count - 1 ELSE 0 END,
             data_bytes = CASE WHEN data_bytes > ? THEN data_bytes - ? ELSE 0 END
         WHERE plugin_id = ? AND domain = ?",
        params![bytes, bytes, plugin_id, domain],
    )?;
    Ok(existing)
}

fn query_field_kind(
    shape: &StoredDomainShape,
    projection: Option<&[String]>,
    field: &str,
) -> Option<StorageFieldType> {
    match field {
        "id" => Some(StorageFieldType::Text),
        "revision" | "created_at" | "updated_at" => Some(StorageFieldType::Integer),
        _ => {
            if projection.is_some_and(|columns| !columns.iter().any(|column| column == field)) {
                return None;
            }
            shape.schema.fields.get(field).map(|field| field.kind)
        }
    }
}

fn query_scalar(kind: StorageFieldType, value: &Value) -> PResult<SqlValue> {
    match kind {
        StorageFieldType::Text => value
            .as_str()
            .filter(|text| !text.contains('\0'))
            .map(|text| SqlValue::Text(text.to_owned()))
            .ok_or_else(|| fault(400, "invalid_domain_query")),
        StorageFieldType::Integer => value
            .as_i64()
            .map(SqlValue::Integer)
            .ok_or_else(|| fault(400, "invalid_domain_query")),
        StorageFieldType::Real => value
            .as_f64()
            .filter(|number| number.is_finite())
            .map(SqlValue::Real)
            .ok_or_else(|| fault(400, "invalid_domain_query")),
        StorageFieldType::Boolean => value
            .as_bool()
            .map(|value| SqlValue::Integer(i64::from(value)))
            .ok_or_else(|| fault(400, "invalid_domain_query")),
    }
}

pub(crate) fn query_records(
    conn: &Connection,
    plugin_id: &str,
    domain: &str,
    workshop_id: Option<&str>,
    query: &DomainQuery,
    projection: Option<&[String]>,
) -> PResult<DomainPage> {
    let table = load_table(conn, plugin_id, domain)?;
    let workshop = normalize_workshop(table.shape.scope, workshop_id)?;
    if query.filters.len() > MAX_FILTERS || query.order.len() > MAX_ORDER {
        return Err(fault(400, "invalid_domain_query"));
    }
    let fields = match projection {
        Some(columns) => {
            if columns.is_empty()
                || columns
                    .iter()
                    .any(|column| !table.shape.schema.fields.contains_key(column))
            {
                return Err(fault(500, "stored_domain_view_invalid"));
            }
            columns.to_vec()
        }
        None => all_fields(&table.shape),
    };
    let mut where_parts = Vec::new();
    let mut params_vec = Vec::new();
    if let Some(workshop) = &workshop {
        where_parts.push("\"workshop_id\" = ?".to_owned());
        params_vec.push(SqlValue::Text(workshop.clone()));
    }
    for filter in &query.filters {
        let kind = query_field_kind(&table.shape, projection, &filter.field)
            .ok_or_else(|| fault(400, "invalid_domain_query"))?;
        let column = quote_ident(&filter.field);
        match filter.op {
            DomainFilterOp::IsNull => {
                if !filter.value.is_null() {
                    return Err(fault(400, "invalid_domain_query"));
                }
                where_parts.push(format!("{column} IS NULL"));
            }
            DomainFilterOp::In => {
                let values = filter
                    .value
                    .as_array()
                    .filter(|values| !values.is_empty() && values.len() <= MAX_IN_VALUES)
                    .ok_or_else(|| fault(400, "invalid_domain_query"))?;
                let mut placeholders = Vec::with_capacity(values.len());
                for value in values {
                    if value.is_null() {
                        return Err(fault(400, "invalid_domain_query"));
                    }
                    params_vec.push(query_scalar(kind, value)?);
                    placeholders.push("?");
                }
                where_parts.push(format!("{column} IN ({})", placeholders.join(", ")));
            }
            _ => {
                if filter.value.is_null() {
                    return Err(fault(400, "invalid_domain_query"));
                }
                let op = match filter.op {
                    DomainFilterOp::Eq => "=",
                    DomainFilterOp::Ne => "!=",
                    DomainFilterOp::Lt => "<",
                    DomainFilterOp::Lte => "<=",
                    DomainFilterOp::Gt => ">",
                    DomainFilterOp::Gte => ">=",
                    DomainFilterOp::In | DomainFilterOp::IsNull => unreachable!(),
                };
                params_vec.push(query_scalar(kind, &filter.value)?);
                where_parts.push(format!("{column} {op} ?"));
            }
        }
    }
    let mut order_parts = Vec::new();
    for order in &query.order {
        if query_field_kind(&table.shape, projection, &order.field).is_none() {
            return Err(fault(400, "invalid_domain_query"));
        }
        order_parts.push(format!(
            "{} {}",
            quote_ident(&order.field),
            if order.descending { "DESC" } else { "ASC" }
        ));
    }
    if order_parts.is_empty() {
        order_parts.push("\"created_at\" DESC".to_owned());
    }
    if !query.order.iter().any(|order| order.field == "id") {
        order_parts.push("\"id\" ASC".to_owned());
    }
    let limit = query.limit.unwrap_or(DEFAULT_QUERY_LIMIT);
    let offset = query.offset.unwrap_or(0);
    if limit == 0 || limit > MAX_QUERY_LIMIT || offset > MAX_QUERY_OFFSET {
        return Err(fault(400, "invalid_domain_query"));
    }
    let where_sql = if where_parts.is_empty() {
        String::new()
    } else {
        format!(" WHERE {}", where_parts.join(" AND "))
    };
    let total: i64 = conn.query_row(
        &format!("SELECT COUNT(*) FROM {}{where_sql}", table.table()),
        params_from_iter(params_vec.iter()),
        |row| row.get(0),
    )?;
    let mut page_params = params_vec;
    page_params.push(SqlValue::Integer(limit as i64));
    page_params.push(SqlValue::Integer(offset as i64));
    let mut statement = conn.prepare(&format!(
        "SELECT {} FROM {}{where_sql} ORDER BY {} LIMIT ? OFFSET ?",
        select_columns(&table.shape, &fields),
        table.table(),
        order_parts.join(", ")
    ))?;
    let rows = statement.query_map(params_from_iter(page_params.iter()), |row| {
        read_record_projected(row, &table.shape, &fields)
    })?;
    let mut records = Vec::new();
    for row in rows {
        records.push(row?);
    }
    Ok(DomainPage {
        records,
        total: total.max(0) as usize,
        limit,
        offset,
    })
}

pub(crate) fn recompute_usage(
    conn: &Connection,
    plugin_id: &str,
    domain: &str,
    table_name: &str,
    shape: &StoredDomainShape,
) -> PResult<()> {
    let fields = all_fields(shape);
    let mut statement = conn.prepare(&format!(
        "SELECT {} FROM {}",
        select_columns(shape, &fields),
        quote_ident(table_name)
    ))?;
    let rows = statement.query_map([], |row| read_record_projected(row, shape, &fields))?;
    let mut count = 0i64;
    let mut bytes = 0i64;
    for row in rows {
        let record = row?;
        count += 1;
        bytes += record_bytes(&record.values)? as i64;
    }
    conn.execute(
        "UPDATE plugin_domain_registry
         SET record_count = ?, data_bytes = ?
         WHERE plugin_id = ? AND domain = ?",
        params![count, bytes, plugin_id, domain],
    )?;
    Ok(())
}

impl Database {
    pub fn plugin_domain_get(
        &self,
        plugin_id: &str,
        domain: &str,
        workshop_id: Option<&str>,
        id: &str,
    ) -> PResult<Option<DomainRecord>> {
        let connection = self.lock()?;
        get_record(&connection, plugin_id, domain, workshop_id, id)
    }

    pub fn plugin_domain_create(
        &self,
        plugin_id: &str,
        domain: &str,
        workshop_id: Option<&str>,
        id: Option<&str>,
        values: &Map<String, Value>,
        at: i64,
    ) -> PResult<DomainRecord> {
        self.immediate_transaction(|tx| {
            create_record(tx, plugin_id, domain, workshop_id, id, values, at)
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub fn plugin_domain_update(
        &self,
        plugin_id: &str,
        domain: &str,
        workshop_id: Option<&str>,
        id: &str,
        expected_revision: Option<u64>,
        values: &Map<String, Value>,
        at: i64,
    ) -> PResult<DomainRecord> {
        self.immediate_transaction(|tx| {
            update_record(
                tx,
                plugin_id,
                domain,
                workshop_id,
                id,
                expected_revision,
                values,
                at,
            )
        })
    }

    pub fn plugin_domain_delete(
        &self,
        plugin_id: &str,
        domain: &str,
        workshop_id: Option<&str>,
        id: &str,
        expected_revision: Option<u64>,
    ) -> PResult<DomainRecord> {
        self.immediate_transaction(|tx| {
            delete_record(tx, plugin_id, domain, workshop_id, id, expected_revision)
        })
    }

    pub fn plugin_domain_query(
        &self,
        plugin_id: &str,
        domain: &str,
        workshop_id: Option<&str>,
        query: &DomainQuery,
    ) -> PResult<DomainPage> {
        let connection = self.lock()?;
        query_records(&connection, plugin_id, domain, workshop_id, query, None)
    }

    pub fn plugin_domain_query_view(
        &self,
        reader_plugin_id: &str,
        view_name: &str,
        workshop_id: Option<&str>,
        query: &DomainQuery,
    ) -> PResult<DomainPage> {
        let connection = self.lock()?;
        let row: Option<(String, String, String)> = connection
            .query_row(
                "SELECT owner_plugin_id, domain, columns_json
                 FROM plugin_domain_views
                 WHERE reader_plugin_id = ? AND view_name = ?",
                params![reader_plugin_id, view_name],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?;
        let (owner_plugin_id, domain, columns_json) =
            row.ok_or_else(|| fault(404, "plugin_domain_view_not_found"))?;
        let columns: Vec<String> = serde_json::from_str(&columns_json)
            .map_err(|_| fault(500, "stored_domain_view_invalid"))?;
        query_records(
            &connection,
            &owner_plugin_id,
            &domain,
            workshop_id,
            query,
            Some(&columns),
        )
    }
}
