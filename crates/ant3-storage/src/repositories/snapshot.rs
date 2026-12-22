//! Query a user-supplied immutable SQLite snapshot for the analysis tool.
use crate::{PResult, error::fault};
use rusqlite::{
    Connection, OpenFlags,
    hooks::{AuthAction, AuthContext, Authorization},
    limits::Limit,
    types::ValueRef,
};
use serde_json::{Map, Value, json};
use std::{
    path::Path,
    time::{Duration, Instant},
};

pub fn read_rows(
    path: &Path,
    query: &str,
    cancelled: impl Fn() -> bool + Send + 'static,
) -> PResult<Vec<Value>> {
    let mut uri = url::Url::from_file_path(path).map_err(|_| fault(400, "invalid_path"))?;
    uri.query_pairs_mut()
        .append_pair("mode", "ro")
        .append_pair("immutable", "1");
    let mut db = Connection::open_with_flags(
        uri.as_str(),
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_URI,
    )?;
    db.execute_batch("PRAGMA query_only=ON; PRAGMA trusted_schema=OFF;")?;
    db.set_limit(Limit::SQLITE_LIMIT_LENGTH, 1_000_000)?;
    db.authorizer(Some(|context: AuthContext<'_>| match context.action {
        AuthAction::Read { .. }
        | AuthAction::Select
        | AuthAction::Recursive
        | AuthAction::Function { .. } => Authorization::Allow,
        _ => Authorization::Deny,
    }))?;
    let deadline = Instant::now() + Duration::from_secs(55);
    db.progress_handler(
        1000,
        Some(move || cancelled() || Instant::now() >= deadline),
    )?;
    let mut stmt = db.prepare(query)?;
    if !stmt.readonly() {
        return Err(fault(400, "snapshot_read_only"));
    }
    let names: Vec<String> = stmt.column_names().map(str::to_owned).collect();
    let mut rows = stmt.query([])?;
    let mut result = Vec::new();
    let mut bytes = 0usize;
    while let Some(row) = rows.next()? {
        if result.len() == 100_000 {
            return Err(fault(400, "expected_records"));
        }
        let mut record = Map::new();
        for (index, name) in names.iter().enumerate() {
            let value = match row.get_ref(index)? {
                ValueRef::Null => Value::Null,
                ValueRef::Integer(value) => json!(value),
                ValueRef::Real(value) if value.is_finite() => json!(value),
                ValueRef::Real(_) => return Err(fault(400, "invalid_numeric_data")),
                ValueRef::Text(value) => json!(
                    std::str::from_utf8(value).map_err(|_| fault(400, "snapshot_utf8_required"))?
                ),
                ValueRef::Blob(value) => json!(format!(
                    "b'{}'",
                    value
                        .iter()
                        .flat_map(|byte| std::ascii::escape_default(*byte))
                        .map(char::from)
                        .collect::<String>()
                )),
            };
            record.entry(name.clone()).or_insert(value);
        }
        let value = Value::Object(record);
        bytes = bytes.saturating_add(serde_json::to_vec(&value)?.len());
        if bytes > 128 * 1024 * 1024 {
            return Err(fault(400, "snapshot_result_too_large"));
        }
        result.push(value);
    }
    Ok(result)
}
