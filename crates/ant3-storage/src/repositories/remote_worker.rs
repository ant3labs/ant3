use crate::{Database, PResult, fault};
use rusqlite::OptionalExtension as _;

impl Database {
    pub fn clear_remote_worker_connection(&self, token: &str) -> PResult<()> {
        self.immediate_transaction(|tx| {
            tx.execute(
                "DELETE FROM remote_worker_connection WHERE id=1 AND json_extract(body,'$.token')=?",
                [token],
            )?;
            Ok(())
        })
    }

    pub fn has_active_runs(&self) -> PResult<bool> {
        let connection = self.lock()?;
        Ok(connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM runs WHERE state IN ('queued','running'))",
            [],
            |row| row.get(0),
        )?)
    }

    pub fn save_remote_worker_connection(&self, body: &str) -> PResult<()> {
        self.immediate_transaction(|tx| {
            tx.execute(
                "INSERT INTO remote_worker_connection(id,body) VALUES(1,?)
                 ON CONFLICT(id) DO UPDATE SET body=excluded.body",
                [body],
            )?;
            Ok(())
        })
    }

    pub fn load_remote_worker_connection(&self) -> PResult<Option<String>> {
        let connection = self.lock()?;
        Ok(connection
            .query_row(
                "SELECT body FROM remote_worker_connection WHERE id=1",
                [],
                |row| row.get(0),
            )
            .optional()?)
    }

    pub fn require_state(&self, table: &str) -> PResult<()> {
        let connection = self.lock()?;
        let exists: bool = connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name=?)",
            [table],
            |row| row.get(0),
        )?;
        if exists {
            Ok(())
        } else {
            Err(fault(500, "storage_schema_incomplete"))
        }
    }
}
