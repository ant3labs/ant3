//! Durable runtime cursors for manifest-declared event subscriptions.
use crate::{Database, PResult};
use rusqlite::{OptionalExtension, params};

impl Database {
    pub fn contribution_event_cursor(
        &self,
        plugin_id: &str,
        subscription_id: &str,
    ) -> PResult<Option<i64>> {
        let connection = self.lock()?;
        Ok(connection
            .query_row(
                "SELECT cursor FROM contribution_event_cursors
                 WHERE plugin_id=? AND subscription_id=?",
                params![plugin_id, subscription_id],
                |row| row.get(0),
            )
            .optional()?)
    }

    pub fn save_contribution_event_cursor(
        &self,
        plugin_id: &str,
        subscription_id: &str,
        cursor: i64,
        at: i64,
    ) -> PResult<()> {
        self.immediate_transaction(|tx| {
            tx.execute(
                "INSERT INTO contribution_event_cursors(plugin_id,subscription_id,cursor,updated_at)
                 VALUES(?,?,?,?)
                 ON CONFLICT(plugin_id,subscription_id)
                 DO UPDATE SET cursor=max(cursor,excluded.cursor),updated_at=excluded.updated_at",
                params![plugin_id, subscription_id, cursor, at],
            )?;
            Ok(())
        })
    }

    pub fn latest_event_seq(&self) -> PResult<i64> {
        let connection = self.lock()?;
        Ok(connection.query_row(
            "SELECT coalesce(max(seq),0) FROM events WHERE ledger_internal=0",
            [],
            |row| row.get(0),
        )?)
    }
}
