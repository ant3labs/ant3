//! Per-Run host configuration snapshots used for deterministic resume checks.

use crate::{Database, PResult, fault};
use rusqlite::{OptionalExtension as _, params};
use serde_json::Value;

impl Database {
    /// Store the first snapshot for a Run. Later deliveries read the captured
    /// body and return the current digest so callers can record drift.
    pub fn ensure_run_config_snapshot(
        &self,
        run: &str,
        digest: &str,
        body: &Value,
        at: i64,
    ) -> PResult<(Value, String, bool)> {
        self.immediate_transaction(|tx| {
            let existing: Option<(String, String)> = tx
                .query_row(
                    "SELECT digest,body FROM run_configs WHERE run_id=?",
                    [run],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?;
            if let Some((stored_digest, stored_body)) = existing {
                let body = serde_json::from_str(&stored_body)?;
                return Ok((body, stored_digest, false));
            }
            let serialized = serde_json::to_string(body)?;
            tx.execute(
                "INSERT INTO run_configs(run_id,captured_at,digest,body) VALUES(?,?,?,?)",
                params![run, at, digest, serialized],
            )?;
            Ok((body.clone(), digest.to_owned(), true))
        })
    }

    pub fn run_config_snapshot(&self, run: &str) -> PResult<Option<Value>> {
        let body: Option<String> = self
            .lock()?
            .query_row(
                "SELECT body FROM run_configs WHERE run_id=?",
                [run],
                |row| row.get(0),
            )
            .optional()?;
        body.map(|body| serde_json::from_str(&body).map_err(Into::into))
            .transpose()
    }

    pub fn run_config_digest(&self, run: &str) -> PResult<Option<String>> {
        Ok(self
            .lock()?
            .query_row(
                "SELECT digest FROM run_configs WHERE run_id=?",
                [run],
                |row| row.get(0),
            )
            .optional()?)
    }

    pub fn require_run_config_snapshot(&self, run: &str) -> PResult<Value> {
        self.run_config_snapshot(run)?
            .ok_or_else(|| fault(404, "run_config_not_found"))
    }
}
