//! Storage-owned persistence for the distributed workshop adapter.
//!
//! Workshop coordination is an application concern, while the durable command
//! log and its SQLite representation belong to Storage.  The API in this file
//! deliberately returns values and domain-neutral records so callers never
//! need a connection, transaction, or SQL statement.

use crate::{Database, PResult};
use rusqlite::{OptionalExtension as _, params};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommandOwner {
    pub fingerprint: String,
    pub owner: String,
}

impl Database {
    pub fn prepare_workshop_knowledge(&self) -> PResult<()> {
        self.immediate_transaction(|tx| {
            tx.execute_batch(
                "CREATE TEMP TABLE IF NOT EXISTS workshop_knowledge(
                    workshop TEXT,peer TEXT,topic TEXT,aspect TEXT,body TEXT,seen INTEGER,
                    PRIMARY KEY(workshop,peer,topic,aspect));",
            )?;
            Ok(())
        })
    }

    /// Atomically claim an idempotent workshop command and return its durable
    /// owner.  A retry with the same key is accepted only when its fingerprint
    /// matches the first proposal.
    pub fn reserve_workshop_command(
        &self,
        workshop: &str,
        key: &str,
        fingerprint: &str,
        owner: &str,
        body: &str,
        created_at: i64,
    ) -> PResult<CommandOwner> {
        self.transaction(|tx| {
            tx.execute(
                "INSERT OR IGNORE INTO workshop_commands(workshop,key,fingerprint,owner,body,created_at)
                 VALUES(?,?,?,?,?,?)",
                params![workshop, key, fingerprint, owner, body, created_at],
            )?;
            let row = tx.query_row(
                "SELECT fingerprint,owner FROM workshop_commands WHERE workshop=? AND key=?",
                params![workshop, key],
                |row| {
                    Ok(CommandOwner {
                        fingerprint: row.get(0)?,
                        owner: row.get(1)?,
                    })
                },
            )?;
            Ok(row)
        })
    }

    pub fn finish_workshop_command(
        &self,
        workshop: &str,
        key: &str,
        fingerprint: &str,
        status: u16,
    ) -> PResult<()> {
        self.immediate_transaction(|tx| {
            tx.execute(
                "UPDATE workshop_commands SET status=?,body=NULL
                 WHERE workshop=? AND key=? AND fingerprint=?",
                params![status, workshop, key, fingerprint],
            )?;
            Ok(())
        })
    }

    pub fn workshop_command_owner(
        &self,
        workshop: &str,
        key: &str,
    ) -> PResult<Option<String>> {
        let connection = self.lock()?;
        Ok(connection
            .query_row(
                "SELECT owner FROM workshop_commands WHERE workshop=? AND key=?",
                params![workshop, key],
                |row| row.get(0),
            )
            .optional()?)
    }

    pub fn stale_workshop_commands(
        &self,
        workshop: &str,
        before: i64,
        limit: usize,
    ) -> PResult<Vec<String>> {
        let connection = self.lock()?;
        let mut statement = connection.prepare(
            "SELECT body FROM workshop_commands
             WHERE workshop=? AND body IS NOT NULL AND created_at<?
             ORDER BY created_at LIMIT ?",
        )?;
        Ok(statement
            .query_map(params![workshop, before, limit as i64], |row| row.get(0))?
            .collect::<Result<Vec<_>, _>>()?)
    }

    pub fn touch_workshop_command(&self, workshop: &str, key: &str, at: i64) -> PResult<()> {
        self.immediate_transaction(|tx| {
            tx.execute(
                "UPDATE workshop_commands SET created_at=?
                 WHERE workshop=? AND key=? AND body IS NOT NULL",
                params![at, workshop, key],
            )?;
            Ok(())
        })
    }

    pub fn running_workshop_tasks(&self) -> PResult<usize> {
        let connection = self.lock()?;
        Ok(connection.query_row(
            "SELECT count(*) FROM runs WHERE state IN ('queued','running')",
            [],
            |row| row.get(0),
        )?)
    }

    pub fn workshop_membership_body(&self) -> PResult<Option<String>> {
        let connection = self.lock()?;
        Ok(connection
            .query_row(
                "SELECT body FROM workshop_membership WHERE id=1",
                [],
                |row| row.get(0),
            )
            .optional()?)
    }

    pub fn workshop_mirror(&self, workshop: &str, peer: &str) -> PResult<Option<(i64, String)>> {
        let connection = self.lock()?;
        Ok(connection
            .query_row(
                "SELECT version,body FROM workshop_mirrors WHERE workshop=? AND peer=?",
                params![workshop, peer],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?)
    }

    pub fn cleanup_workshop_ceilings(&self, peer_ids: &[String]) -> PResult<()> {
        self.immediate_transaction(|tx| {
            let keys = tx
                .prepare("SELECT key FROM settings WHERE key LIKE 'workshop-ceiling:%'")?
                .query_map([], |row| row.get::<_, String>(0))?
                .collect::<Result<Vec<_>, _>>()?;
            for key in keys {
                if !peer_ids
                    .iter()
                    .any(|peer| key == format!("workshop-ceiling:{peer}"))
                {
                    tx.execute("DELETE FROM settings WHERE key=?", [key])?;
                }
            }
            Ok(())
        })
    }
}
