//! Persistent device-wide model usage rows for sliding-window caps.

use crate::{Database, PResult};
use rusqlite::params;
use serde_json::Value;

#[derive(Clone, Debug)]
pub struct GlobalUsageRecord {
    pub at: i64,
    pub purpose: String,
    pub tokens: i64,
    pub unknown_usage: bool,
}

impl Database {
    pub fn append_global_model_usage(
        &self,
        at: i64,
        purpose: &str,
        tokens: i64,
        unknown_usage: bool,
        cutoff_at: i64,
    ) -> PResult<()> {
        self.immediate_transaction(|tx| {
            tx.execute(
                "INSERT INTO global_model_usage(at,purpose,tokens,unknown_usage) VALUES(?,?,?,?)",
                params![at, purpose, tokens.max(0), unknown_usage as i64],
            )?;
            tx.execute("DELETE FROM global_model_usage WHERE at < ?", [cutoff_at])?;
            Ok(())
        })
    }

    pub fn global_model_usage_since(&self, since: i64) -> PResult<Vec<GlobalUsageRecord>> {
        let connection = self.lock()?;
        let mut statement = connection.prepare(
            "SELECT at,purpose,tokens,unknown_usage FROM global_model_usage
             WHERE at>=? ORDER BY at,id",
        )?;
        let rows = statement.query_map([since], |row| {
            Ok(GlobalUsageRecord {
                at: row.get(0)?,
                purpose: row.get(1)?,
                tokens: row.get(2)?,
                unknown_usage: row.get::<_, i64>(3)? != 0,
            })
        })?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }
}

pub fn usage_window_rows(database: &Database, since: i64) -> PResult<Vec<GlobalUsageRecord>> {
    database.global_model_usage_since(since)
}

pub fn latest_global_usage_at(database: &Database) -> PResult<Option<i64>> {
    let value: Option<i64> =
        database
            .lock()?
            .query_row("SELECT max(at) FROM global_model_usage", [], |row| {
                row.get(0)
            })?;
    Ok(value)
}

pub fn clear_global_usage_before(database: &Database, cutoff_at: i64) -> PResult<usize> {
    database.immediate_transaction(|tx| {
        Ok(tx.execute("DELETE FROM global_model_usage WHERE at < ?", [cutoff_at])?)
    })
}

pub fn global_usage_summary(database: &Database, since: i64) -> PResult<Value> {
    let rows = database.global_model_usage_since(since)?;
    let mut tokens = 0i64;
    let mut requests = 0i64;
    let mut unknown = 0i64;
    for row in &rows {
        tokens = tokens.saturating_add(row.tokens);
        requests = requests.saturating_add(1);
        if row.unknown_usage {
            unknown = unknown.saturating_add(1);
        }
    }
    Ok(serde_json::json!({
        "tokens": tokens,
        "requests": requests,
        "unknown_usage": unknown,
    }))
}
