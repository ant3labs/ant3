//! SQL operations for instance lifecycle transitions.

use crate::PResult;
use rusqlite::{OptionalExtension as _, Transaction, params};

pub fn instance_state_tx(tx: &Transaction<'_>, agent: &str) -> PResult<Option<String>> {
    Ok(tx
        .query_row("SELECT state FROM instances WHERE id=?", [agent], |row| row.get(0))
        .optional()?)
}

pub fn active_instance_runs_tx(
    tx: &Transaction<'_>,
    agent: &str,
) -> PResult<Vec<(String, String)>> {
    let mut statement = tx.prepare(
        "SELECT id,state FROM runs WHERE instance_id=?
         AND state IN ('queued','running','waiting') AND cancel_requested=0",
    )?;
    Ok(statement
        .query_map([agent], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<Result<Vec<_>, _>>()?)
}

pub fn instance_has_active_runs_tx(tx: &Transaction<'_>, agent: &str) -> PResult<bool> {
    Ok(tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM runs WHERE instance_id=?
         AND state IN ('queued','running','waiting'))",
        [agent],
        |row| row.get(0),
    )?)
}

pub fn set_instance_state_tx(tx: &Transaction<'_>, agent: &str, state: &str) -> PResult<()> {
    tx.execute("UPDATE instances SET state=? WHERE id=?", params![state, agent])?;
    Ok(())
}

pub fn expiring_instances_tx(tx: &Transaction<'_>, at: i64) -> PResult<Vec<String>> {
    let mut statement = tx.prepare(
        "SELECT id FROM instances WHERE state!='terminated' AND expires_at<=?",
    )?;
    Ok(statement
        .query_map([at], |row| row.get(0))?
        .collect::<Result<Vec<_>, _>>()?)
}

pub fn draining_instances_tx(tx: &Transaction<'_>) -> PResult<Vec<String>> {
    let mut statement = tx.prepare(
        "SELECT id FROM instances WHERE state='draining'
         AND NOT EXISTS(SELECT 1 FROM runs WHERE instance_id=instances.id
             AND state IN ('queued','running','waiting'))",
    )?;
    Ok(statement
        .query_map([], |row| row.get(0))?
        .collect::<Result<Vec<_>, _>>()?)
}

pub fn exists_tx(tx: &Transaction<'_>, agent: &str) -> PResult<bool> {
    Ok(tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM instances WHERE id=?)",
        [agent],
        |row| row.get(0),
    )?)
}

pub fn active_sessions_tx(tx: &Transaction<'_>) -> PResult<Vec<String>> {
    let mut statement = tx.prepare("SELECT id FROM instances WHERE state IN ('busy','draining')")?;
    Ok(statement
        .query_map([], |row| row.get(0))?
        .collect::<Result<Vec<_>, _>>()?)
}

impl crate::Database {
    pub fn instance_exists(&self, agent: &str) -> PResult<bool> {
        let connection = self.lock()?;
        Ok(connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM instances WHERE id=?)",
            [agent],
            |row| row.get(0),
        )?)
    }

    pub fn active_sessions(&self) -> PResult<Vec<String>> {
        let connection = self.lock()?;
        let mut statement =
            connection.prepare("SELECT id FROM instances WHERE state IN ('busy','draining')")?;
        statement
            .query_map([], |row| row.get(0))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(Into::into)
    }
}
