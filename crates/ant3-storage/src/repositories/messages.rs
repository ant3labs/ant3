//! Message read models and durable message persistence primitives.
use crate::{PResult, error::fault};
use rusqlite::{OptionalExtension, Transaction};
use serde_json::Value;

const SELECT: &str = "SELECT json_object('seq',m.seq,'id',m.id,'sender_kind',m.sender_kind,'sender_instance_id',m.sender_instance_id,'source_run_id',m.source_run_id,'recipient_id',m.recipient_id,'text_preview',substr(m.text,1,160),'correlation_id',m.correlation_id,'causation_id',m.causation_id,'depth',m.depth,'created_at',m.created_at,'delivery_state',m.delivery_state,'delivery_attempts',m.delivery_attempts,'delivered_at',m.delivered_at,'delivery_error',m.delivery_error,'inbox_state',m.inbox_state,'run_id',m.inbox_run_id,'received_at',m.received_at,'ack_at',m.ack_at,'finished_at',m.finished_at,'error',m.inbox_error,'resolution',coalesce(m.inbox_resolution,m.delivery_resolution),'resolved_at',coalesce(m.inbox_resolved_at,m.delivery_resolved_at)) FROM messages m";

pub fn detail(tx: &Transaction<'_>, id: &str) -> PResult<Value> {
    let body: String = tx
        .query_row(&format!("{SELECT} WHERE m.id=?"), [id], |row| row.get(0))
        .optional()?
        .ok_or_else(|| fault(404, "message_not_found"))?;
    let mut result: Value = serde_json::from_str(&body)?;
    result["text"] = tx
        .query_row("SELECT text FROM messages WHERE id=?", [id], |row| {
            row.get::<_, String>(0)
        })?
        .into();
    Ok(result)
}

pub fn list(
    tx: &Transaction<'_>,
    after: i64,
    limit: usize,
    instance: Option<&str>,
    direction: &str,
) -> PResult<(Vec<Value>, i64, bool)> {
    let mut statement = tx.prepare(&format!(
        "{SELECT} WHERE m.seq>? AND (? IS NULL OR (?='outbox' AND m.sender_instance_id=?) OR (?!='outbox' AND m.recipient_id=?)) ORDER BY m.seq LIMIT ?"
    ))?;
    let mut rows = statement
        .query_map(
            rusqlite::params![after, instance, direction, instance, direction, instance, limit + 1],
            |row| row.get::<_, String>(0),
        )?
        .map(|row| Ok(serde_json::from_str::<Value>(&row?)?))
        .collect::<PResult<Vec<_>>>()?;
    let more = rows.len() > limit;
    rows.truncate(limit);
    let next = rows.last().and_then(|value| value["seq"].as_i64()).unwrap_or(after);
    Ok((rows, next, more))
}

pub fn recent(tx: &Transaction<'_>, limit: usize) -> PResult<Vec<Value>> {
    let mut statement = tx.prepare(&format!("{SELECT} ORDER BY m.seq DESC LIMIT ?"))?;
    statement
        .query_map([limit], |row| row.get::<_, String>(0))?
        .map(|row| Ok(serde_json::from_str::<Value>(&row?)?))
        .collect()
}
