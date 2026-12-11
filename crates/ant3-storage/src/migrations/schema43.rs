use crate::{PResult, error::fault};
use rusqlite::{Transaction, params};
use serde_json::Value;
use std::collections::HashMap;

/// Change generated identities and their references in one transaction. The map
/// contains only actual old IDs, never names, credentials or user-provided keys.
pub(super) fn migrate(tx: &Transaction<'_>) -> PResult<()> {
    let entities = [
        ("board_tasks", "id", "task"),
        ("fleets", "id", "fleet"),
        ("instances", "id", "agent"),
        ("runs", "id", "run"),
        ("commands", "operation_id", "operation"),
        ("messages", "id", "message"),
        ("workspace_artifacts", "id", "fileartifact"),
        ("board_verifications", "id", "audit"),
    ];
    tx.execute_batch(
        "PRAGMA defer_foreign_keys=ON;
         CREATE TEMP TABLE id_upgrade(old TEXT PRIMARY KEY, new TEXT NOT NULL UNIQUE);",
    )?;
    for (table, column, kind) in entities {
        let prefix = format!("{kind}_");
        tx.execute(
            &format!(
                "INSERT INTO id_upgrade
             SELECT {column}, substr({column}, length(?1)+1) FROM {table}
             WHERE substr({column},1,length(?1))=?1
               AND length({column})=length(?1)+32
               AND substr({column},length(?1)+1) NOT GLOB '*[^0-9A-Fa-f]*'"
            ),
            [&prefix],
        )?;
    }
    tx.execute_batch(
        "INSERT INTO id_upgrade
         SELECT worker_id, substr(worker_id,8) FROM (
           SELECT worker_id FROM run_leases UNION
           SELECT json_extract(body,'$.worker_id') FROM events
             WHERE kind='run.claimed' AND json_valid(body)
         )
         WHERE substr(worker_id,1,7)='worker_' AND length(worker_id)=39
           AND substr(worker_id,8) NOT GLOB '*[^0-9A-Fa-f]*';",
    )?;
    let ids: HashMap<String, String> = {
        let mut stmt = tx.prepare("SELECT old,new FROM id_upgrade")?;
        stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<Result<_, _>>()?
    };
    if !ids.is_empty() {
        for (table, column, _) in entities {
            rewrite_column(tx, table, column)?;
        }
        for (table, columns) in [
            ("instances", &["fleet_id"][..]),
            ("runs", &["instance_id", "review_task_id"]),
            ("run_waits", &["run_id"]),
            ("run_pauses", &["run_id"]),
            ("task_inputs", &["root_id", "run_id"]),
            ("run_input_cursors", &["run_id"]),
            ("run_leases", &["run_id", "worker_id"]),
            ("remote_worker_polls", &["worker_id"]),
            ("remote_run_dispatches", &["run_id"]),
            ("sessions", &["id"]),
            ("commands", &["run_id", "operation_fleet_id"]),
            ("events", &["subject", "ledger_root_id", "ledger_run_id"]),
            ("fleet_slots", &["fleet_id", "instance_id"]),
            (
                "messages",
                &[
                    "sender_instance_id",
                    "source_run_id",
                    "recipient_id",
                    "correlation_id",
                    "causation_id",
                    "inbox_run_id",
                ],
            ),
            ("workspace_artifacts", &["instance_id", "run_id"]),
            (
                "board_tasks",
                &[
                    "root_id",
                    "parent_id",
                    "instance_id",
                    "run_id",
                    "source_run_id",
                    "progress_run_id",
                ],
            ),
            ("board_schedules", &["task_id", "last_task_id"]),
            ("board_conversation_context", &["task_id"]),
            ("board_task_attachments", &["task_id"]),
            (
                "board_members",
                &[
                    "instance_id",
                    "root_id",
                    "task_id",
                    "run_id",
                    "claimed_task_id",
                    "via_message",
                ],
            ),
            ("board_traces", &["root_id"]),
            (
                "board_verifications",
                &["task_id", "fleet_id", "instance_id", "run_id"],
            ),
            ("board_notes", &["root_id", "source_run_id"]),
            ("board_title_jobs", &["task_id"]),
            ("board_portable_tasks", &["task_id"]),
            ("ant_numbers", &["instance_id"]),
            ("thread_reading_positions", &["root_id"]),
        ] {
            if table_exists(tx, table)? {
                for column in columns {
                    rewrite_column(tx, table, column)?;
                }
            }
        }
        for (table, column) in [
            ("events", "body"),
            ("runs", "report"),
            ("runs", "review_result"),
            ("sessions", "body"),
            ("board_tasks", "result"),
            ("board_conversation_context", "snapshot"),
            ("commands", "response"),
            ("workshop_history", "snapshot"),
        ] {
            // The desktop history cache is owned by the App and is optional.
            if table_exists(tx, table)? {
                rewrite_json_column(tx, table, column, &ids)?;
            }
        }
        rewrite_commands(tx, &ids)?;
    }
    tx.execute_batch("DROP TABLE id_upgrade;")?;
    if tx.prepare("PRAGMA foreign_key_check")?.exists([])? {
        return Err(fault(500, "id_upgrade_foreign_key_violation"));
    }
    Ok(())
}

fn table_exists(tx: &Transaction<'_>, table: &str) -> PResult<bool> {
    Ok(tx
        .prepare("SELECT 1 FROM sqlite_schema WHERE type='table' AND name=?1")?
        .exists([table])?)
}

fn rewrite_column(tx: &Transaction<'_>, table: &str, column: &str) -> PResult<()> {
    tx.execute(
        &format!(
            "UPDATE {table} SET {column}=(SELECT new FROM id_upgrade WHERE old={table}.{column})
                  WHERE {column} IN (SELECT old FROM id_upgrade)"
        ),
        [],
    )?;
    Ok(())
}

fn rewrite_json_column(
    tx: &Transaction<'_>,
    table: &str,
    column: &str,
    ids: &HashMap<String, String>,
) -> PResult<()> {
    let mut select = tx.prepare(&format!(
        "SELECT rowid,{column} FROM {table} WHERE rowid>?1 AND {column} IS NOT NULL
         ORDER BY rowid LIMIT 64"
    ))?;
    let mut update = tx.prepare(&format!("UPDATE {table} SET {column}=?1 WHERE rowid=?2"))?;
    let mut after = i64::MIN;
    loop {
        let rows = select
            .query_map([after], |row| {
                Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        if rows.is_empty() {
            return Ok(());
        }
        for (row, raw) in rows {
            after = row;
            let Ok(mut value) = serde_json::from_str(&raw) else {
                continue;
            };
            let mut changed = rewrite_json(&mut value, ids);
            if table == "sessions" {
                changed |= rewrite_session_deliveries(&mut value, ids);
            }
            if changed {
                update.execute(params![value.to_string(), row])?;
            }
        }
    }
}

fn rewrite_session_deliveries(value: &mut Value, ids: &HashMap<String, String>) -> bool {
    let Some(fields) = value.as_object_mut() else {
        return false;
    };
    let mut changed = false;
    if let Some(Value::String(delivery)) = fields.get_mut("active_delivery")
        && let Some(new) = delivery_key(delivery, ids)
    {
        *delivery = new;
        changed = true;
    }
    for name in ["inputs", "completed"] {
        if let Some(entries) = fields.get_mut(name).and_then(Value::as_object_mut) {
            for (key, entry) in std::mem::take(entries) {
                let next = delivery_key(&key, ids);
                changed |= next.is_some();
                entries.insert(next.unwrap_or(key), entry);
            }
        }
    }
    if let Some(events) = fields.get_mut("events").and_then(Value::as_array_mut) {
        for event in events {
            changed |= rewrite_session_deliveries(event, ids);
        }
    }
    changed
}

fn delivery_key(key: &str, ids: &HashMap<String, String>) -> Option<String> {
    let (encoded, retry) = key
        .rsplit_once("]#")
        .map_or((key.to_owned(), None), |(key, suffix)| {
            (format!("{key}]"), Some(suffix))
        });
    let (source, id): (String, String) = serde_json::from_str(&encoded).ok()?;
    if source != "platform" {
        return None;
    }
    let (run, resume) = id
        .split_once(":resume:")
        .map_or((id.as_str(), None), |(run, count)| (run, Some(count)));
    let bare = ids.get(run)?;
    let id = resume.map_or_else(|| bare.clone(), |count| format!("{bare}:resume:{count}"));
    let mut encoded = serde_json::to_string(&(source, id)).ok()?;
    if let Some(retry) = retry {
        encoded.push('#');
        encoded.push_str(retry);
    }
    Some(encoded)
}

fn rewrite_json(value: &mut Value, ids: &HashMap<String, String>) -> bool {
    match value {
        Value::String(text) => {
            if let Some(id) = ids.get(text) {
                text.clone_from(id);
                return true;
            }
            false
        }
        Value::Array(items) => items
            .iter_mut()
            .fold(false, |changed, item| rewrite_json(item, ids) | changed),
        Value::Object(fields) => {
            let mut changed = false;
            for (key, value) in std::mem::take(fields) {
                let key = match ids.get(&key) {
                    Some(id) => {
                        changed = true;
                        id.clone()
                    }
                    None => key,
                };
                let mut value = value;
                changed |= rewrite_json(&mut value, ids);
                fields.insert(key, value);
            }
            changed
        }
        _ => false,
    }
}

fn rewrite_commands(tx: &Transaction<'_>, ids: &HashMap<String, String>) -> PResult<()> {
    let mut statement = tx.prepare("SELECT rowid,scope,key,fingerprint FROM commands")?;
    let rows = statement
        .query_map([], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    drop(statement);
    for (row, scope, key, fingerprint) in rows {
        let scope_id = scope
            .rsplit_once(':')
            .and_then(|(head, id)| ids.get(id).map(|new| format!("{head}:{new}")));
        let key_id = if scope == "platform" {
            let segments = if key.starts_with("message:run:") {
                5
            } else if key.starts_with("message:operator:") {
                4
            } else if ["fleet-action:", "message-action:", "energy:", "run:"]
                .iter()
                .any(|prefix| key.starts_with(prefix))
            {
                3
            } else {
                1
            };
            (segments > 1).then(|| replace_segments(&key, segments, ids))
        } else if scope == "remote.settle" {
            Some(replace_segments(&key, 2, ids))
        } else {
            None
        };
        // Only these fingerprints take a runtime ID from a typed input. In
        // particular, the publication fingerprint includes original user text.
        let next_fingerprint = if scope.starts_with("board:run-control:") {
            Some(replace_segments(&fingerprint, 2, ids))
        } else if scope.starts_with("board:review:") || key.starts_with("message:") {
            // Preserve the field ordering of the typed input serializer.
            let mut next = fingerprint.clone();
            if let Ok(body) = serde_json::from_str::<Value>(&fingerprint) {
                for field in ["run_id", "correlation_id", "causation_id"] {
                    if let Some(old) = body[field].as_str()
                        && let Some(new) = ids.get(old)
                    {
                        next = next.replace(
                            &format!("\"{field}\":\"{old}\""),
                            &format!("\"{field}\":\"{new}\""),
                        );
                    }
                }
            }
            Some(next)
        } else {
            None
        };
        if scope_id.is_some() || key_id.is_some() || next_fingerprint.is_some() {
            tx.execute(
                "UPDATE commands SET scope=?1,key=?2,fingerprint=?3 WHERE rowid=?4",
                params![
                    scope_id.unwrap_or(scope),
                    key_id.unwrap_or(key),
                    next_fingerprint.unwrap_or(fingerprint),
                    row
                ],
            )?;
        }
    }
    Ok(())
}

fn replace_segments(text: &str, count: usize, ids: &HashMap<String, String>) -> String {
    let mut parts: Vec<_> = text.splitn(count, ':').collect();
    let last = parts.len().saturating_sub(1);
    for part in &mut parts[..last] {
        if let Some(id) = ids.get(*part) {
            *part = id;
        }
    }
    parts.join(":")
}
