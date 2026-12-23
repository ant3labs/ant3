//! Device-local Core activation and outstanding collaboration work.
use crate::{PResult, fault};
use rusqlite::{OptionalExtension, Transaction, params};

const KEY: &str = "core_enabled";

pub fn enabled(tx: &Transaction<'_>) -> PResult<bool> {
    let value: Option<String> = tx
        .query_row("SELECT value FROM settings WHERE key=?", [KEY], |row| {
            row.get(0)
        })
        .optional()?;
    Ok(value
        .map(|value| serde_json::from_str::<bool>(&value))
        .transpose()?
        .unwrap_or(true))
}

impl crate::Database {
    pub fn core_enabled(&self) -> PResult<bool> {
        let connection = self.lock()?;
        let value: Option<String> = connection
            .query_row("SELECT value FROM settings WHERE key=?", [KEY], |row| {
                row.get(0)
            })
            .optional()?;
        Ok(value
            .map(|value| serde_json::from_str::<bool>(&value))
            .transpose()?
            .unwrap_or(true))
    }

    pub fn core_activity(&self, at: i64) -> PResult<Activity> {
        let connection = self.lock()?;
        let enabled: Option<String> = connection
            .query_row("SELECT value FROM settings WHERE key=?", [KEY], |row| {
                row.get(0)
            })
            .optional()?;
        let enabled = enabled
            .map(|value| serde_json::from_str::<bool>(&value))
            .transpose()?
            .unwrap_or(true);
        let executions = connection.query_row(
            "SELECT count(*) FROM (
                SELECT run_id FROM board_members WHERE processed=0 AND run_id IS NOT NULL
                UNION SELECT run_id FROM board_verifications WHERE state='running' AND run_id IS NOT NULL
                UNION SELECT inbox_run_id FROM messages WHERE inbox_state IN ('queued','running') AND inbox_run_id IS NOT NULL
            )",
            [],
            |row| row.get(0),
        )?;
        let routing = connection.query_row(
            "SELECT count(*) FROM board_tasks WHERE routing_state='routing' AND routing_retry_at>?",
            [at],
            |row| row.get(0),
        )?;
        let pending_tasks = connection.query_row(
            "SELECT count(*) FROM board_tasks WHERE state IN ('scheduled','staged','pending','waiting')",
            [],
            |row| row.get(0),
        )?;
        Ok(Activity {
            enabled,
            executions,
            routing,
            pending_tasks,
        })
    }
}

pub fn require_enabled(tx: &Transaction<'_>) -> PResult<()> {
    if !enabled(tx)? {
        return Err(fault(409, "core_plugin_disabled"));
    }
    Ok(())
}

/// Keep the timestamp of the transition, including across unrelated settings saves.
pub fn set_enabled(tx: &Transaction<'_>, value: bool, at: i64) -> PResult<bool> {
    if enabled(tx)? == value {
        return Ok(false);
    }
    if value {
        let disabled_at: i64 = tx.query_row(
            "SELECT updated_at FROM settings WHERE key=?",
            [KEY],
            |row| row.get(0),
        )?;
        tx.execute(
            "UPDATE board_verifications SET expires_at=expires_at+max(0,?1-max(created_at,?2))
             WHERE state='pending' AND run_id IS NULL",
            params![at, disabled_at],
        )?;
        tx.execute(
            "UPDATE board_tasks SET routing_retry_at=NULL WHERE state='pending' AND route_state='unassigned'
             AND routing_error='core_plugin_disabled'",
            [],
        )?;
    }
    super::settings::upsert_setting(tx, KEY, if value { "true" } else { "false" }, at)?;
    Ok(true)
}

pub struct Activity {
    pub enabled: bool,
    pub executions: usize,
    pub routing: usize,
    pub pending_tasks: usize,
}

pub fn activity(tx: &Transaction<'_>, at: i64) -> PResult<Activity> {
    let executions = tx.query_row(
        "SELECT count(*) FROM (
            SELECT run_id FROM board_members WHERE processed=0 AND run_id IS NOT NULL
            UNION SELECT run_id FROM board_verifications WHERE state='running' AND run_id IS NOT NULL
            UNION SELECT inbox_run_id FROM messages WHERE inbox_state IN ('queued','running') AND inbox_run_id IS NOT NULL
        )",
        [], |row|row.get(0),
    )?;
    let routing = super::routing::routing_inflight_tx(tx, at)?;
    let pending_tasks = tx.query_row(
        "SELECT count(*) FROM board_tasks WHERE state IN ('scheduled','staged','pending','waiting')",
        [], |row|row.get(0),
    )?;
    Ok(Activity {
        enabled: enabled(tx)?,
        executions,
        routing,
        pending_tasks,
    })
}
