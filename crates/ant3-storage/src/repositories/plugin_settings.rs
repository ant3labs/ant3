//! Persistence for built-in plugin activation toggles.
use crate::{Database, PResult};
use rusqlite::{OptionalExtension, params};
use std::collections::BTreeMap;

impl Database {
    pub fn builtin_plugin_states(&self) -> PResult<BTreeMap<String, bool>> {
        let connection = self.lock()?;
        let mut statement = connection.prepare("SELECT id,enabled FROM builtin_plugin_states")?;
        let rows = statement.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)? != 0))
        })?;
        let mut states = BTreeMap::new();
        for row in rows {
            let (id, enabled) = row?;
            states.insert(id, enabled);
        }
        Ok(states)
    }

    pub fn builtin_plugin_enabled(&self, id: &str, default: bool) -> PResult<bool> {
        let connection = self.lock()?;
        let value: Option<i64> = connection
            .query_row(
                "SELECT enabled FROM builtin_plugin_states WHERE id=?",
                [id],
                |row| row.get(0),
            )
            .optional()?;
        Ok(value.map(|value| value != 0).unwrap_or(default))
    }

    pub fn set_builtin_plugin_enabled(&self, id: &str, enabled: bool, at: i64) -> PResult<bool> {
        self.immediate_transaction(|tx| {
            let current: Option<i64> = tx
                .query_row(
                    "SELECT enabled FROM builtin_plugin_states WHERE id=?",
                    [id],
                    |row| row.get(0),
                )
                .optional()?;
            if current.is_some_and(|value| (value != 0) == enabled) {
                return Ok(false);
            }
            tx.execute(
                "INSERT INTO builtin_plugin_states(id,enabled,updated_at) VALUES(?,?,?)
                 ON CONFLICT(id) DO UPDATE SET enabled=excluded.enabled,updated_at=excluded.updated_at",
                params![id, enabled as i64, at],
            )?;
            crate::repositories::events::append_tx(
                tx,
                "plugin.activation_changed",
                id,
                &serde_json::json!({"enabled":enabled}),
                at,
            )?;
            Ok(true)
        })
    }
}
