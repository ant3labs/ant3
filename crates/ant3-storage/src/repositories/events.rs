use crate::{Database, PResult, fault};
use rusqlite::params;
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
                    params![run, body.to_string(), ant3_domain::now()],
                )?;
            }
            Ok(())
    }


    pub fn events_after(&self, after: i64) -> PResult<Vec<Value>> {
        self.event_rows(
            "SELECT seq,kind,subject,body,at FROM events WHERE ledger_internal=0 AND seq>? ORDER BY seq LIMIT 200",
            [after],
        )
    }

    pub fn latest_events(&self, limit: i64) -> PResult<Vec<Value>> {
        let mut rows = self.event_rows(
            "SELECT seq,kind,subject,body,at FROM events WHERE ledger_internal=0 ORDER BY seq DESC LIMIT ?",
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
                params![kind, subject, body.to_string(), ant3_domain::now()],
            )?;
            Ok(())
        })
    }
}
