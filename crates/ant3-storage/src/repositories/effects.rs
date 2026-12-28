//! Persistent tool-effect ledger for crash recovery.

use crate::PResult;
use rusqlite::{OptionalExtension as _, params};

impl crate::Database {
    #[allow(clippy::too_many_arguments)]
    pub fn begin_tool_effect(
        &self,
        attempt_id: &str,
        call_id: &str,
        tool: &str,
        effect_policy: &str,
        effect_key: Option<&str>,
        args_digest: &str,
        at: i64,
    ) -> PResult<()> {
        self.immediate_transaction(|tx| {
            tx.execute(
                "INSERT INTO tool_effects
                   (attempt_id,call_id,tool,effect_policy,effect_key,args_digest,status,created_at,updated_at)
                 VALUES (?1,?2,?3,?4,?5,?6,'intent',?7,?7)
                 ON CONFLICT(attempt_id,call_id) DO UPDATE SET
                   tool=excluded.tool,effect_policy=excluded.effect_policy,
                   effect_key=excluded.effect_key,args_digest=excluded.args_digest,
                   status='intent',result_digest=NULL,updated_at=excluded.updated_at",
                params![
                    attempt_id,
                    call_id,
                    tool,
                    effect_policy,
                    effect_key,
                    args_digest,
                    at
                ],
            )?;
            Ok(())
        })
    }

    pub fn finish_tool_effect(
        &self,
        attempt_id: &str,
        call_id: &str,
        status: &str,
        result_digest: Option<&str>,
        at: i64,
    ) -> PResult<()> {
        self.immediate_transaction(|tx| {
            tx.execute(
                "UPDATE tool_effects SET status=?,result_digest=?,updated_at=?
                 WHERE attempt_id=? AND call_id=?",
                params![status, result_digest, at, attempt_id, call_id],
            )?;
            Ok(())
        })
    }

    pub fn tool_effect_statuses(
        &self,
        attempt_id: &str,
    ) -> PResult<std::collections::BTreeMap<String, String>> {
        let connection = self.lock()?;
        let mut statement = connection.prepare(
            "SELECT call_id,status FROM tool_effects WHERE attempt_id=? ORDER BY call_id",
        )?;
        let rows = statement.query_map([attempt_id], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?;
        let mut map = std::collections::BTreeMap::new();
        for row in rows {
            let (call, status) = row?;
            map.insert(call, status);
        }
        Ok(map)
    }

    pub fn prune_tool_effects(&self, cutoff_at: i64) -> PResult<usize> {
        self.immediate_transaction(|tx| {
            let mut total = 0usize;
            loop {
                let removed = tx.execute(
                    "DELETE FROM tool_effects WHERE rowid IN (
                         SELECT e.rowid FROM tool_effects e
                         WHERE e.updated_at < ?1
                           AND (
                               NOT EXISTS(SELECT 1 FROM runs r WHERE r.id=e.attempt_id)
                               OR EXISTS(SELECT 1 FROM runs r WHERE r.id=e.attempt_id
                                         AND r.state IN ('completed','failed','cancelled','interrupted'))
                           )
                         LIMIT 2000
                     )",
                    params![cutoff_at],
                )?;
                total += removed;
                if removed < 2000 {
                    break;
                }
            }
            Ok(total)
        })
    }

    pub fn tool_effect(
        &self,
        attempt_id: &str,
        call_id: &str,
    ) -> PResult<Option<(String, String, Option<String>)>> {
        let connection = self.lock()?;
        Ok(connection
            .query_row(
                "SELECT tool,effect_policy,status FROM tool_effects
                 WHERE attempt_id=? AND call_id=?",
                params![attempt_id, call_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?)
    }
}
