//! Idempotency and operation command counters.

use crate::{Database, PResult};
use rusqlite::params;

pub fn command_count_for_scope_tx(
    tx: &rusqlite::Transaction<'_>,
    scope: &str,
) -> PResult<usize> {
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
