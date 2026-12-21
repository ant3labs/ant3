use crate::{Database, PResult};
use rusqlite::{OptionalExtension as _, params};
use serde_json::Value;

impl Database {
    pub fn setting_json(&self, key: &str) -> PResult<Option<String>> {
        let connection = self.lock()?;
        Ok(connection
            .query_row(
                "SELECT json_extract(value,'$') FROM settings WHERE key=?",
                [key],
                |row| row.get(0),
            )
            .optional()?)
    }

    pub fn set_setting_json(&self, key: &str, value: &str) -> PResult<()> {
        self.immediate_transaction(|tx| {
            tx.execute(
                "INSERT INTO settings(key,value,updated_at) VALUES(?,json_quote(?),unixepoch()*1000)
                 ON CONFLICT(key) DO UPDATE SET value=excluded.value,updated_at=excluded.updated_at",
                params![key, value],
            )?;
            Ok(())
        })
    }

    pub fn desktop_preference(&self, key: &str) -> PResult<Option<String>> {
        let connection = self.lock()?;
        Ok(connection
            .query_row("SELECT value FROM desktop_preferences WHERE key=?", [key], |row| {
                row.get(0)
            })
            .optional()?)
    }

    pub fn desktop_provider_connections(
        &self,
    ) -> PResult<std::collections::BTreeMap<String, bool>> {
        let Some(saved) = self.desktop_preference("acp_provider_checks")? else {
            return Ok(Default::default());
        };
        let value: Value = serde_json::from_str(&saved).unwrap_or_default();
        Ok(value
            .as_object()
            .into_iter()
            .flatten()
            .filter_map(|(id, value)| {
                let status = match value["status"].as_str()? {
                    "Connected" => true,
                    "Unavailable" | "LoginRequired" => false,
                    _ => return None,
                };
                Some((id.clone(), status))
            })
            .collect())
    }

    pub fn owned_workspace_ids(&self) -> PResult<std::collections::HashSet<String>> {
        let connection = self.lock()?;
        let mut statement = connection.prepare(
            "SELECT id FROM instances UNION SELECT 'agent_' || id FROM instances
             UNION SELECT 'task-' || id FROM board_tasks",
        )?;
        Ok(statement
            .query_map([], |row| row.get::<_, String>(0))?
            .collect::<Result<_, _>>()?)
    }
}
