use crate::{Database, PResult, fault};
use rusqlite::{Connection, OpenFlags, params};
use std::time::Duration;
use serde_json::{Value, json};

pub fn append_tx(
    tx: &rusqlite::Transaction<'_>,
    kind: &str,
    subject: &str,
    body: &Value,
    at: i64,
) -> PResult<()> {
    tx.execute(
        "INSERT INTO events(kind,subject,body,at) VALUES(?,?,?,?)",
        rusqlite::params![kind, subject, body.to_string(), at],
    )?;
    Ok(())
}

pub fn append_ledger_tx(
    tx: &rusqlite::Transaction<'_>,
    kind: &str,
    root: &str,
    run: Option<&str>,
    body: &Value,
    at: i64,
) -> PResult<bool> {
    Ok(tx.execute(
        "INSERT INTO events(kind,subject,body,at,ledger_root_id,ledger_run_id)
         VALUES(?1,?2,?3,?4,?2,?5) ON CONFLICT DO NOTHING",
        rusqlite::params![kind, root, body.to_string(), at, run],
    )? == 1)
}

impl Database {
    pub fn record_remote_tool_completion(
        &self,
        run: &str,
        worker: &str,
        name: &str,
        call_id: &str,
        body: Value,
    ) -> PResult<()> {
        self.immediate_transaction(|tx| {
            Self::record_remote_tool_completion_tx(tx, run, worker, name, call_id, body)
        })
    }

    pub fn record_remote_tool_completion_tx(
        tx: &rusqlite::Transaction<'_>,
        run: &str,
        worker: &str,
        name: &str,
        call_id: &str,
        body: Value,
    ) -> PResult<()> {
        let state: i64 = tx.query_row(
            "SELECT coalesce(max(kind='execution.tool_completed'),-1) FROM events
                 WHERE subject=? AND kind IN ('execution.tool_started','execution.tool_completed')
                   AND json_extract(body,'$.worker_id')=?
                   AND json_extract(body,'$.data.call.name')=?
                   AND json_extract(body,'$.data.call.id')=?",
            params![run, worker, name, call_id],
            |row| row.get(0),
        )?;
        if state < 0 {
            return Err(fault(409, "tool_not_started"));
        }
        if state == 0 {
            tx.execute(
                "INSERT INTO events(kind,subject,body,at) VALUES('execution.tool_completed',?,?,?)",
                params![run, body.to_string(), crate::now()],
            )?;
        }
        Ok(())
    }

    pub fn events_after(&self, after: i64) -> PResult<Vec<Value>> {
        self.event_rows(
            "SELECT e.seq,e.kind,e.subject,coalesce(t.body,e.body),e.at FROM events e
             LEFT JOIN workshop_turns t ON t.seq=e.seq
             WHERE e.ledger_internal=0 AND e.seq>? ORDER BY e.seq LIMIT 200",
            [after],
        )
    }

    pub fn latest_events(&self, limit: i64) -> PResult<Vec<Value>> {
        let mut rows = self.event_rows(
            "SELECT e.seq,e.kind,e.subject,coalesce(t.body,e.body),e.at FROM events e
             LEFT JOIN workshop_turns t ON t.seq=e.seq
             WHERE e.ledger_internal=0 ORDER BY e.seq DESC LIMIT ?",
            [limit],
        )?;
        rows.reverse();
        Ok(rows)
    }

    fn event_rows(&self, sql: &str, params: impl rusqlite::Params) -> PResult<Vec<Value>> {
        let connection = self.lock()?;
        let rows = connection
            .prepare(sql)?
            .query_map(params, |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, i64>(4)?,
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        rows.into_iter()
            .map(|(seq, kind, subject, body, at)| {
                Ok(json!({"seq":seq,"kind":kind,"subject":subject,"data":serde_json::from_str::<Value>(&body)?,"at":at}))
            })
            .collect()
    }

    pub fn append_event(&self, kind: &str, subject: &str, body: Value) -> PResult<()> {
        self.immediate_transaction(|tx| {
            tx.execute(
                "INSERT INTO events(kind,subject,body,at) VALUES(?,?,?,?)",
                params![kind, subject, body.to_string(), crate::now()],
            )?;
            Ok(())
        })
    }
}


impl Database {
    pub fn prune_stream_events(&self, cutoff_at: i64, limit: usize) -> PResult<usize> {
        if limit == 0 {
            return Ok(0);
        }
        self.immediate_transaction(|tx| {
            Ok(tx.execute(
                "DELETE FROM events WHERE seq IN (
                   SELECT e.seq FROM events e
                   JOIN runs r ON r.id=e.subject
                   WHERE e.kind='execution.text_delta' AND e.at < ?1
                     AND r.state IN ('completed','failed','cancelled','interrupted')
                   ORDER BY e.seq LIMIT ?2
                 )",
                params![cutoff_at, limit as i64],
            )?)
        })
    }

    pub fn prune_terminal_sessions(&self, cutoff_at: i64, limit: usize) -> PResult<usize> {
        if limit == 0 {
            return Ok(0);
        }
        self.immediate_transaction(|tx| {
            let ids = {
                let mut statement = tx.prepare(
                    "SELECT h.id FROM session_headers h
                     LEFT JOIN instances i ON i.id=h.id
                     WHERE (i.id IS NULL OR i.state='terminated') AND h.updated_at < ?1
                       AND NOT EXISTS (
                         SELECT 1 FROM runs r
                         WHERE r.instance_id=h.id
                           AND r.state IN ('queued','running','waiting')
                       )
                     ORDER BY h.updated_at LIMIT ?2",
                )?;
                statement
                    .query_map(params![cutoff_at, limit as i64], |row| row.get::<_, String>(0))?
                    .collect::<Result<Vec<_>, _>>()?
            };
            for id in &ids {
                tx.execute("DELETE FROM session_events WHERE session_id=?", [id])?;
                tx.execute("DELETE FROM session_headers WHERE id=?", [id])?;
            }
            Ok(ids.len())
        })
    }

    pub fn maintain_storage(&self) -> PResult<Value> {
        // Effect-ledger rows are only consulted while a Run is active; expire rows
        // for long-settled or deleted Runs and orphan sessions on each maintenance pass.
        let pruned_tool_effects =
            self.prune_tool_effects(crate::now() - 7 * 24 * 60 * 60 * 1000)?;
        let connection = self.lock()?;
        connection.execute_batch("PRAGMA optimize;")?;
        let (busy, log, checkpointed): (i64, i64, i64) =
            connection.query_row("PRAGMA wal_checkpoint(PASSIVE)", [], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?))
            })?;
        Ok(json!({
            "busy": busy != 0,
            "wal_frames": log,
            "checkpointed_frames": checkpointed,
            "pruned_tool_effects": pruned_tool_effects,
        }))
    }

    fn storage_stats_with(connection: &Connection, path: Option<&str>) -> PResult<Value> {
        let page_count: i64 = connection.pragma_query_value(None, "page_count", |row| row.get(0))?;
        let page_size: i64 = connection.pragma_query_value(None, "page_size", |row| row.get(0))?;
        let freelist_count: i64 =
            connection.pragma_query_value(None, "freelist_count", |row| row.get(0))?;
        let wal_bytes = path.map_or(0, |file| {
            let wal = std::path::PathBuf::from(format!("{file}-wal"));
            std::fs::metadata(wal).map_or(0, |metadata| metadata.len() as i64)
        });
        let count = |table: &str| -> PResult<i64> {
            Ok(connection.query_row(&format!("SELECT count(*) FROM {table}"), [], |row| row.get(0))?)
        };
        let workshop_sessions = count("workshop_sessions")?;
        let workshop_session_events = count("workshop_session_events")?;
        let running_runs: i64 = connection.query_row(
            "SELECT count(*) FROM runs WHERE state='running'",
            [],
            |row| row.get(0),
        )?;
        Ok(json!({
            "database_bytes": page_count * page_size,
            "free_bytes": freelist_count * page_size,
            "wal_bytes": wal_bytes,
            "sessions": count("session_headers")? + workshop_sessions,
            "session_events": count("session_events")? + workshop_session_events,
            "workshop_sessions": workshop_sessions,
            "workshop_session_events": workshop_session_events,
            "workshop_turns": count("workshop_turns")?,
            "events": count("events")?,
            "running_runs": running_runs,
        }))
    }

    pub fn storage_stats(&self) -> PResult<Value> {
        let path: Option<String> = {
            let connection = self.lock()?;
            connection
                .query_row(
                    "SELECT file FROM pragma_database_list WHERE name='main'",
                    [],
                    |row| row.get::<_, Option<String>>(0),
                )
                .ok()
                .flatten()
                .filter(|file| !file.is_empty())
        };
        if let Some(file) = path.as_deref().filter(|file| std::path::Path::new(file).exists())
            && let Ok(reader) =
                Connection::open_with_flags(file, OpenFlags::SQLITE_OPEN_READ_ONLY)
        {
            let _ = reader.busy_timeout(Duration::from_millis(500));
            let _ = reader.execute_batch("PRAGMA query_only=ON;");
            if let Ok(stats) = Self::storage_stats_with(&reader, path.as_deref()) {
                return Ok(stats);
            }
        }
        let connection = self.lock()?;
        Self::storage_stats_with(&connection, path.as_deref())
    }
}
