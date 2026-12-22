//! Storage-owned chat event read models.
use crate::PResult;
use rusqlite::{OptionalExtension, Transaction, params};

pub type ChatEventRow = (i64,i64,String);

pub fn message_by_key(tx: &Transaction<'_>, key: &str) -> PResult<Option<ChatEventRow>> {
    Ok(tx.query_row(
        "SELECT seq,at,body FROM events WHERE kind='chat.message' AND subject=?",
        [key], |row| Ok((row.get(0)?,row.get(1)?,row.get(2)?)),
    ).optional()?)
}

pub fn message_quote(tx: &Transaction<'_>, seq: i64) -> PResult<Option<String>> {
    Ok(tx.query_row(
        "SELECT substr(json_extract(body,'$.text'),1,160) FROM events WHERE kind='chat.message' AND seq=?",
        [seq], |row| row.get(0),
    ).optional()?)
}

pub fn messages_before(tx: &Transaction<'_>, before: i64, limit: usize) -> PResult<Vec<ChatEventRow>> {
    let mut statement = tx.prepare(
        "SELECT seq,at,body FROM events WHERE kind='chat.message' AND seq<? ORDER BY seq DESC LIMIT ?",
    )?;
    statement.query_map(params![before,limit], |row| Ok((row.get(0)?,row.get(1)?,row.get(2)?)))?
        .collect::<Result<Vec<_>, _>>().map_err(Into::into)
}

pub fn latest_seq(tx: &Transaction<'_>) -> PResult<i64> {
    Ok(tx.query_row("SELECT coalesce(max(seq),0) FROM events", [], |row| row.get(0))?)
}

pub fn latest_public_seq(tx: &Transaction<'_>) -> PResult<i64> {
    Ok(tx.query_row("SELECT coalesce(max(seq),0) FROM events WHERE ledger_internal=0", [], |row| row.get(0))?)
}
