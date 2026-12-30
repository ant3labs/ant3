use crate::{Database, PResult};
use rusqlite::{OptionalExtension as _, params};
use serde_json::Value;

pub fn load_rows(tx: &rusqlite::Transaction<'_>) -> PResult<Vec<(String, String)>> {
    let mut statement = tx.prepare("SELECT key,value FROM settings")?;
    Ok(statement
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<Result<Vec<_>, _>>()?)
}

impl Database {
    pub fn save_platform_settings(
        &self,
        core_enabled: bool,
        rows: &[(String, String)],
        at: i64,
    ) -> PResult<()> {
        self.immediate_transaction(|tx| {
            if crate::repositories::plugin_state::set_enabled(tx, core_enabled, at)? {
                crate::repositories::events::append_tx(
                    tx,
                    "plugin.activation_changed",
                    "ant3-core",
                    &serde_json::json!({"enabled":core_enabled}),
                    at,
                )?;
            }
            for (key, value) in rows {
                upsert_setting(tx, key, value, at)?;
            }
            Ok(())
        })
    }

    pub fn settings_rows(&self) -> PResult<Vec<(String, String)>> {
        let connection = self.lock()?;
        let mut statement = connection.prepare("SELECT key,value FROM settings")?;
        statement
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(Into::into)
    }

    pub fn workshop_ceiling_values(&self) -> PResult<Vec<String>> {
        let connection = self.lock()?;
        let mut statement =
            connection.prepare("SELECT value FROM settings WHERE key LIKE 'workshop-ceiling:%'")?;
        statement
            .query_map([], |row| row.get(0))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(Into::into)
    }

    pub fn upsert_setting_value(&self, key: &str, value: &str, at: i64) -> PResult<()> {
        self.immediate_transaction(|tx| {
            tx.execute(
                "INSERT INTO settings(key,value,updated_at) VALUES(?,?,?)
                 ON CONFLICT(key) DO UPDATE SET value=excluded.value,updated_at=excluded.updated_at",
                params![key, value, at],
            )?;
            Ok(())
        })
    }
}

pub fn workshop_ceiling_values(tx: &rusqlite::Transaction<'_>) -> PResult<Vec<String>> {
    let mut statement =
        tx.prepare("SELECT value FROM settings WHERE key LIKE 'workshop-ceiling:%'")?;
    Ok(statement
        .query_map([], |row| row.get(0))?
        .collect::<Result<Vec<_>, _>>()?)
}

pub fn upsert_setting(
    tx: &rusqlite::Transaction<'_>,
    key: &str,
    value: &str,
    at: i64,
) -> PResult<()> {
    tx.execute(
        "INSERT INTO settings(key,value,updated_at) VALUES(?,?,?)
         ON CONFLICT(key) DO UPDATE SET value=excluded.value,updated_at=excluded.updated_at",
        rusqlite::params![key, value, at],
    )?;
    Ok(())
}

impl Database {
    pub fn ensure_prompt_cache_namespace(&self) -> PResult<String> {
        self.immediate_transaction(|tx| {
            let load = || {
                tx.query_row(
                    "SELECT json_extract(value,'$') FROM settings WHERE key='prompt_cache_namespace'",
                    [],
                    |row| row.get::<_, String>(0),
                )
                .optional()
            };
            if let Some(id) = load()? {
                return Ok(id);
            }
            tx.execute(
                "INSERT OR IGNORE INTO settings(key,value,updated_at)
                 VALUES ('prompt_cache_namespace',json_quote(lower(hex(randomblob(16)))),unixepoch()*1000)",
                [],
            )?;
            Ok(load()?.unwrap_or_default())
        })
    }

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
        if let Ok(Some(value)) = super::desktop_store::read_preference(self.path(), key) {
            return Ok(value);
        }
        let connection = self.lock()?;
        Ok(connection
            .query_row(
                "SELECT value FROM desktop_preferences WHERE key=?",
                [key],
                |row| row.get(0),
            )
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
