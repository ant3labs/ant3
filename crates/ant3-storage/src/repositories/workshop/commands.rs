use super::*;

impl Database {
    /// Atomically claim an idempotent workshop command and return its durable
    /// owner. A retry with the same key is accepted only when its fingerprint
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
}
