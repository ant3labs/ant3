use crate::repositories::types::CliServerStatus;
use crate::{Database, PResult};
use rusqlite::{OptionalExtension as _, params};

impl Database {
    pub fn register_cli_server(&self, port: u16, version: &str) -> PResult<String> {
        self.immediate_transaction(|tx| {
            Ok(tx.query_row(
                "INSERT OR REPLACE INTO cli_server(id,generation,port,request,version)
                 VALUES(1,hex(randomblob(16)),?,NULL,?) RETURNING generation",
                params![port, version],
                |row| row.get(0),
            )?)
        })
    }

    pub fn clear_cli_server(&self, generation: &str) -> PResult<()> {
        self.immediate_transaction(|tx| {
            tx.execute("DELETE FROM cli_server WHERE generation=?", [generation])?;
            Ok(())
        })
    }

    pub fn cli_server_status(&self) -> PResult<Option<CliServerStatus>> {
        let connection = self.lock()?;
        Ok(connection
            .query_row(
                "SELECT generation,port,version FROM cli_server WHERE id=1",
                [],
                |row| {
                    Ok(CliServerStatus {
                        generation: row.get(0)?,
                        port: row.get(1)?,
                        version: row.get(2)?,
                    })
                },
            )
            .optional()?)
    }

    pub fn cli_server_request(&self, generation: &str) -> PResult<Option<String>> {
        let connection = self.lock()?;
        Ok(connection
            .query_row(
                "SELECT request FROM cli_server WHERE generation=?",
                [generation],
                |row| row.get(0),
            )
            .optional()?)
    }

    pub fn request_cli_server(&self, generation: &str, request: &str) -> PResult<bool> {
        self.immediate_transaction(|tx| {
            Ok(tx.execute(
                "UPDATE cli_server SET request=? WHERE generation=? AND request IS NULL",
                params![request, generation],
            )? == 1)
        })
    }

    pub fn cli_output_mode(&self) -> PResult<Option<String>> {
        let connection = self.lock()?;
        Ok(connection
            .query_row(
                "SELECT value FROM cli_preferences WHERE key='output_mode'",
                [],
                |row| row.get(0),
            )
            .optional()?)
    }

    pub fn set_cli_output_mode(&self, mode: &str) -> PResult<()> {
        self.immediate_transaction(|tx| {
            tx.execute(
                "INSERT INTO cli_preferences(key,value) VALUES('output_mode',?)
                 ON CONFLICT(key) DO UPDATE SET value=excluded.value",
                [mode],
            )?;
            Ok(())
        })
    }
}
