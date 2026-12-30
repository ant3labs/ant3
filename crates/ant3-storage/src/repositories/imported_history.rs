//! Read-only access to the optional desktop conversation archive.
use crate::PResult;
use rusqlite::{Connection, OpenFlags, params};
use serde_json::{Value, json};
use std::{path::Path, time::Duration};

fn open(path: &Path) -> PResult<Option<Connection>> {
    if !path.is_file() {
        return Ok(None);
    }
    let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    db.busy_timeout(Duration::from_secs(1))?;
    let exists: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name='agent_imported_sessions')",
        [],
        |row| row.get(0),
    )?;
    Ok(exists.then_some(db))
}

pub fn has(path: &Path) -> PResult<bool> {
    if let Some(exists) = super::desktop_store::has_imported_history(path)? {
        return Ok(exists);
    }
    let Some(db) = open(path)? else {
        return Ok(false);
    };
    Ok(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM agent_imported_sessions)",
        [],
        |row| row.get(0),
    )?)
}

pub fn search(path: &Path, query: &str, project: Option<&str>) -> PResult<Option<Value>> {
    if let Some(result) = super::desktop_store::search_imported_history(path, query, project)? {
        return Ok(Some(result));
    }
    let Some(db) = open(path)? else {
        return Ok(None);
    };
    let mut statement = db.prepare(
        "WITH matches AS (
            SELECT s.provider_id,s.source,s.session_id,s.title,s.project,s.modified_at,
                   m.key AS message_index,m.value->>'role' AS role,m.value->>'text' AS text,
                   instr(lower(m.value->>'text'),lower(?1)) AS hit
            FROM agent_imported_sessions s,
                 json_each(CASE WHEN json_valid(s.messages) THEN s.messages ELSE '[]' END) m
            WHERE (?2 IS NULL OR instr(lower(s.project),lower(?2))>0)
         ), ranked AS (
            SELECT *,row_number() OVER (
                PARTITION BY source,session_id ORDER BY modified_at DESC,message_index DESC,provider_id
            ) AS rank
            FROM matches WHERE hit>0
         )
         SELECT provider_id,source,session_id,title,project,modified_at,message_index,role,
                substr(text,max(hit-160,1),480)
         FROM ranked WHERE rank=1
         ORDER BY modified_at DESC,source,session_id LIMIT 8",
    )?;
    let rows = statement.query_map(params![query, project], |row| {
        Ok(json!({
            "session":{"provider_id":row.get::<_,String>(0)?,"source":row.get::<_,String>(1)?,"session_id":row.get::<_,String>(2)?},
            "title":row.get::<_,String>(3)?,"project":row.get::<_,String>(4)?,
            "modified_at":row.get::<_,i64>(5)?,"message_index":row.get::<_,i64>(6)?,
            "role":row.get::<_,String>(7)?,"excerpt":row.get::<_,String>(8)?,
        }))
    })?;
    Ok(Some(
        json!({"matches":rows.collect::<rusqlite::Result<Vec<_>>>()?}),
    ))
}

pub fn read(
    path: &Path,
    provider_id: &str,
    source: &str,
    session_id: &str,
    message_index: u32,
) -> PResult<Option<Value>> {
    if let Some(result) = super::desktop_store::read_imported_history(
        path,
        provider_id,
        source,
        session_id,
        message_index,
    )? {
        return Ok(Some(result));
    }
    let Some(db) = open(path)? else {
        return Ok(None);
    };
    let mut statement = db.prepare(
        "SELECT s.title,s.project,m.key,m.value->>'role',m.value->>'text',0
         FROM agent_imported_sessions s,
              json_each(CASE WHEN json_valid(s.messages) THEN s.messages ELSE '[]' END) m
         WHERE s.provider_id=?1 AND s.source=?2 AND s.session_id=?3
           AND m.key BETWEEN ?4 AND ?5 ORDER BY m.key",
    )?;
    let mut rows = statement.query(params![
        provider_id,
        source,
        session_id,
        message_index.saturating_sub(2),
        message_index.saturating_add(2)
    ])?;
    let mut result = json!({"messages":[]});
    while let Some(row) = rows.next()? {
        result["title"] = row.get::<_, String>(0)?.into();
        result["project"] = row.get::<_, String>(1)?.into();
        result["messages"].as_array_mut().unwrap().push(json!({
            "message_index":row.get::<_,i64>(2)?,"role":row.get::<_,String>(3)?,
            "text":row.get::<_,String>(4)?,"truncated":row.get::<_,bool>(5)?,
        }));
    }
    result["session"] = json!({"provider_id":provider_id,"source":source,"session_id":session_id});
    Ok(Some(result))
}
