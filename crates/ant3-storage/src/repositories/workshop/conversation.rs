//! Durable Workshop turns and their links to explicitly confirmed board tasks.

use crate::{PResult, fault};
use rusqlite::{OptionalExtension as _, Transaction, params};
use serde_json::Value;

pub(crate) fn record_turn(
    tx: &Transaction<'_>,
    instance: &str,
    key: &str,
    run: &str,
    message: &Value,
    at: i64,
) -> PResult<i64> {
    tx.execute(
        "INSERT INTO workshop_sessions(id) VALUES(?) ON CONFLICT(id) DO NOTHING",
        [instance],
    )?;
    tx.execute(
        "INSERT INTO events(kind,subject,body,at) VALUES('chat.message',?,'{}',?)",
        params![key, at],
    )?;
    let seq = tx.last_insert_rowid();
    tx.execute(
        "INSERT INTO workshop_turns(seq,run_id,body) VALUES(?,?,?)",
        params![seq, run, message.to_string()],
    )?;
    Ok(seq)
}

pub(crate) fn confirmable_turn(tx: &Transaction<'_>, run: &str) -> PResult<i64> {
    tx.query_row(
        "SELECT t.seq FROM workshop_turns t JOIN runs r ON r.id=t.run_id
         WHERE t.run_id=? AND r.state='completed'",
        [run],
        |row| row.get(0),
    )
    .optional()?
    .ok_or_else(|| fault(409, "workshop_reply_unavailable"))
}

pub(crate) fn link_task(tx: &Transaction<'_>, task: &str, turn: i64) -> PResult<()> {
    tx.execute(
        "INSERT INTO workshop_task_origins(task_id,turn_seq) VALUES(?,?)",
        params![task, turn],
    )?;
    Ok(())
}
