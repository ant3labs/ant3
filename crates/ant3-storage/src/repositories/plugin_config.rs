//! Declarative plugin settings persisted as JSON per plugin section.
use crate::{Database, PResult, fault};
use rusqlite::{OptionalExtension, params};
use serde_json::Value;

impl Database {
    pub fn plugin_config_values(
        &self,
        plugin_id: &str,
        section_id: &str,
        scope: &str,
        scope_id: &str,
    ) -> PResult<Option<Value>> {
        let connection = self.lock()?;
        let saved: Option<String> = connection
            .query_row(
                "SELECT body FROM plugin_config
                 WHERE plugin_id=? AND section_id=? AND scope=? AND scope_id=?",
                params![plugin_id, section_id, scope, scope_id],
                |row| row.get(0),
            )
            .optional()?;
        saved
            .map(|value| {
                serde_json::from_str(&value).map_err(|_| fault(500, "stored_plugin_config_invalid"))
            })
            .transpose()
    }

    pub fn save_plugin_config_values(
        &self,
        plugin_id: &str,
        section_id: &str,
        scope: &str,
        scope_id: &str,
        values: &Value,
        at: i64,
    ) -> PResult<()> {
        let body = serde_json::to_string(values)?;
        self.immediate_transaction(|tx| {
            tx.execute(
                "INSERT INTO plugin_config(plugin_id,section_id,scope,scope_id,body,updated_at)
                 VALUES(?,?,?,?,?,?)
                 ON CONFLICT(plugin_id,section_id,scope,scope_id)
                 DO UPDATE SET body=excluded.body,updated_at=excluded.updated_at",
                params![plugin_id, section_id, scope, scope_id, body, at],
            )?;
            Ok(())
        })
    }
}
