//! Durable Workshop turns and their links to explicitly confirmed board tasks.

use crate::{PResult, fault};
use rusqlite::{OptionalExtension as _, Transaction, params};
use serde_json::{Value, json};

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

pub(crate) fn active_turn_seq(tx: &Transaction<'_>, run: &str) -> PResult<i64> {
    tx.query_row(
        "SELECT seq FROM workshop_turns WHERE run_id=?",
        [run],
        |row| row.get(0),
    )
    .optional()?
    .ok_or_else(|| fault(404, "workshop_turn_not_found"))
}

pub(crate) fn link_task(tx: &Transaction<'_>, task: &str, turn: i64) -> PResult<()> {
    let linked = tx.execute(
        "INSERT INTO workshop_task_origins(task_id,turn_seq) VALUES(?,?) ON CONFLICT(turn_seq) DO NOTHING",
        params![task, turn],
    )?;
    if linked == 0 {
        return Err(fault(409, "workshop_turn_already_dispatched"));
    }
    Ok(())
}

/// Revive a previously terminated or suspended Workshop conversation instance
/// so the long-lived Workshop session keeps its Harness history across
/// lifecycle transitions.
pub(crate) fn ensure_instance_ready(
    tx: &Transaction<'_>,
    instance: &str,
    at: i64,
) -> PResult<()> {
    let state: Option<String> = tx
        .query_row(
            "SELECT state FROM instances WHERE id=?",
            [instance],
            |row| row.get(0),
        )
        .optional()?;
    if matches!(state.as_deref(), Some("terminated" | "suspended")) {
        let busy: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM runs WHERE instance_id=? AND state IN ('queued','running','waiting'))",
            [instance],
            |row| row.get(0),
        )?;
        if !busy {
            tx.execute(
                "UPDATE instances SET state='ready', expires_at=NULL WHERE id=?",
                [instance],
            )?;
            crate::repositories::events::append_tx(
                tx,
                "instance.transitioned",
                instance,
                &json!({"from": state, "to": "ready", "reason": "workshop_session_resume"}),
                at,
            )?;
        }
    }
    Ok(())
}

/// Snapshot recent Workshop turns up to and including the confirmed run so the
/// spawned collaboration task inherits the conversation context.
pub(crate) fn confirmation_context(
    tx: &Transaction<'_>,
    run: &str,
    recent_limit: usize,
    older_limit: usize,
) -> PResult<Option<String>> {
    let Some(turn_seq) = tx
        .query_row(
            "SELECT seq FROM workshop_turns WHERE run_id=?",
            [run],
            |row| row.get::<_, i64>(0),
        )
        .optional()?
    else {
        return Ok(None);
    };
    let total = recent_limit + older_limit;
    let mut statement = tx.prepare(
        "SELECT t.seq, json_extract(t.body,'$.text'), r.state, json_extract(r.report,'$.output')
         FROM workshop_turns t
         JOIN runs r ON r.id=t.run_id
         WHERE t.seq<=?1
         ORDER BY t.seq DESC LIMIT ?2",
    )?;
    let rows = statement
        .query_map(params![turn_seq, total as i64], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, Option<String>>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, Option<String>>(3)?,
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    if rows.is_empty() {
        return Ok(None);
    }
    let mut recent = Vec::new();
    let mut older = Vec::new();
    for (index, (seq, user, state, reply)) in rows.into_iter().enumerate().rev() {
        let mut entry = json!({
            "workshop_seq": seq,
            "user": user.unwrap_or_default(),
            "state": state,
        });
        if let Some(reply) = reply.filter(|text| !text.trim().is_empty()) {
            entry["reply"] = json!(reply);
        }
        if index < recent_limit {
            recent.push(shorten_turn(entry, 1500, 2000));
        } else {
            older.push(shorten_turn(entry, 350, 450));
        }
    }
    Ok(Some(
        json!({
            "older_turn_excerpts": older,
            "recent_turns": recent,
            "referenced_task": Value::Null,
        })
        .to_string(),
    ))
}

fn excerpt(text: &str, limit: usize) -> String {
    if text.len() <= limit {
        return text.to_owned();
    }
    let start = text.floor_char_boundary(limit * 2 / 3);
    let end = text.ceil_char_boundary(text.len() - limit / 3);
    format!("{}[…]{}", &text[..start], &text[end..])
}

fn shorten_turn(mut turn: Value, user_limit: usize, reply_limit: usize) -> Value {
    if let Some(user) = turn["user"].as_str() {
        turn["user"] = json!(excerpt(user, user_limit));
    }
    if let Some(reply) = turn["reply"].as_str() {
        turn["reply"] = json!(excerpt(reply, reply_limit));
    }
    turn
}

impl crate::Database {
    pub fn workshop_confirmation_context(
        &self,
        run: &str,
        recent_limit: usize,
        older_limit: usize,
    ) -> PResult<Option<String>> {
        self.transaction(|tx| confirmation_context(tx, run, recent_limit, older_limit))
    }
}
