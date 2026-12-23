//! Idempotency and operation command counters.

use crate::{Database, PResult};
use rusqlite::{OptionalExtension, Transaction, params};

pub fn command_response(
    tx: &Transaction<'_>,
    scope: &str,
    key: &str,
) -> PResult<Option<(String, String)>> {
    Ok(tx
        .query_row(
            "SELECT fingerprint,response FROM commands WHERE scope=? AND key=?",
            params![scope, key],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?)
}

pub fn set_operation_running(tx: &Transaction<'_>, fleet: &str, at: i64) -> PResult<()> {
    tx.execute("UPDATE commands SET operation_state='running',operation_started_at=? WHERE operation_fleet_id=? AND operation_state='pending'", params![at,fleet])?;
    Ok(())
}

pub fn complete_fleet_operations(tx: &Transaction<'_>, fleet: &str, at: i64) -> PResult<usize> {
    Ok(tx.execute("UPDATE commands SET operation_state='completed',operation_finished_at=? WHERE operation_fleet_id=? AND operation_state='running'", params![at,fleet])?)
}

pub fn insert_platform_command(
    tx: &Transaction<'_>,
    key: &str,
    fingerprint: &str,
    response: &str,
) -> PResult<()> {
    tx.execute(
        "INSERT INTO commands(scope,key,fingerprint,response) VALUES('platform',?,?,?)",
        params![key, fingerprint, response],
    )?;
    Ok(())
}

pub fn workspace_command_response(
    tx: &Transaction<'_>,
    run: &str,
    key: &str,
) -> PResult<Option<(String, String)>> {
    Ok(tx
        .query_row(
            "SELECT fingerprint,response FROM commands WHERE scope='workspace:' || ? AND key=?",
            params![run, key],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?)
}

pub fn insert_workspace_command(
    tx: &Transaction<'_>,
    run: &str,
    key: &str,
    fingerprint: &str,
    response: &str,
) -> PResult<()> {
    tx.execute("INSERT INTO commands(scope,key,fingerprint,response,run_id) VALUES('workspace:' || ?1,?2,?3,?4,?1)", params![run,key,fingerprint,response])?;
    Ok(())
}

pub fn command_count_for_scope_tx(tx: &rusqlite::Transaction<'_>, scope: &str) -> PResult<usize> {
    Ok(tx.query_row(
        "SELECT count(*) FROM commands WHERE scope=?",
        [scope],
        |row| row.get(0),
    )?)
}

impl Database {
    pub fn command_count_for_scope(&self, scope: &str) -> PResult<usize> {
        let connection = self.lock()?;
        Ok(connection.query_row(
            "SELECT count(*) FROM commands WHERE scope=?",
            [scope],
            |row| row.get(0),
        )?)
    }

    pub fn operation_fleet_active(&self, fleet: &str) -> PResult<bool> {
        let connection = self.lock()?;
        Ok(connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM commands WHERE operation_fleet_id=?
             AND operation_state IN ('pending','running'))",
            [fleet],
            |row| row.get(0),
        )?)
    }

    pub fn operation_fleet_active_count(&self, fleet: &str) -> PResult<usize> {
        let connection = self.lock()?;
        Ok(connection.query_row(
            "SELECT count(*) FROM commands WHERE operation_fleet_id=?
             AND operation_state IN ('pending','running')",
            [fleet],
            |row| row.get(0),
        )?)
    }

    pub fn run_has_operation(&self, run: &str, scope: &str) -> PResult<bool> {
        let connection = self.lock()?;
        Ok(connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM commands WHERE run_id=? AND scope=?)",
            params![run, scope],
            |row| row.get(0),
        )?)
    }
}
