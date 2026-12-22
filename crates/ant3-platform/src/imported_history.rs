//! Read-only access to the desktop's opt-in conversation imports.
use ant3_storage::error::{PResult, fault};
use crate::store::Store;
use rusqlite::{Connection, OpenFlags, params};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{path::Path, time::Duration};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Lookup {
    query: Option<String>,
    project: Option<String>,
    session: Option<SessionRef>,
    message_index: Option<u32>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SessionRef {
    provider_id: String,
    source: String,
    session_id: String,
}

struct Archive {
    db: Connection,
}

impl Archive {
    fn open(path: &Path) -> PResult<Option<Self>> {
        if !path.is_file() {
            return Ok(None);
        }
        let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        db.busy_timeout(Duration::from_secs(1))?;
        let exists: bool = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_schema
             WHERE type='table' AND name='agent_imported_sessions')",
            [],
            |row| row.get(0),
        )?;
        Ok(exists.then_some(Self { db }))
    }

    fn search(&self, query: &str, project: Option<&str>) -> PResult<Value> {
        let mut statement = self.db.prepare(
            "WITH matches AS (
                SELECT s.provider_id, s.source, s.session_id, s.title, s.project, s.modified_at,
                       m.key AS message_index, m.value->>'role' AS role, m.value->>'text' AS text,
                       instr(lower(m.value->>'text'), lower(?1)) AS hit
                FROM agent_imported_sessions s,
                     json_each(CASE WHEN json_valid(s.messages) THEN s.messages ELSE '[]' END) m
                WHERE (?2 IS NULL OR instr(lower(s.project), lower(?2)) > 0)
             ), ranked AS (
                SELECT *, row_number() OVER (
                    PARTITION BY source, session_id ORDER BY modified_at DESC, message_index DESC, provider_id
                ) AS rank
                FROM matches WHERE hit > 0
             )
             SELECT provider_id, source, session_id, title, project, modified_at, message_index, role,
                    substr(text, max(hit - 160, 1), 480)
             FROM ranked WHERE rank = 1
             ORDER BY modified_at DESC, source, session_id LIMIT 8",
        )?;
        let rows = statement.query_map(params![query, project], |row| {
            Ok(json!({
                "session": {
                    "provider_id": row.get::<_, String>(0)?,
                    "source": row.get::<_, String>(1)?,
                    "session_id": row.get::<_, String>(2)?,
                },
                "title": row.get::<_, String>(3)?,
                "project": row.get::<_, String>(4)?,
                "modified_at": row.get::<_, i64>(5)?,
                "message_index": row.get::<_, i64>(6)?,
                "role": row.get::<_, String>(7)?,
                "excerpt": row.get::<_, String>(8)?,
            }))
        })?;
        Ok(json!({"matches": rows.collect::<rusqlite::Result<Vec<_>>>()?}))
    }

    fn read(&self, session: SessionRef, message_index: u32) -> PResult<Value> {
        let mut statement = self.db.prepare(
            "SELECT s.title, s.project, m.key, m.value->>'role', substr(m.value->>'text', 1, 1600),
                    length(m.value->>'text') > 1600
             FROM agent_imported_sessions s,
                  json_each(CASE WHEN json_valid(s.messages) THEN s.messages ELSE '[]' END) m
             WHERE s.provider_id = ?1 AND s.source = ?2 AND s.session_id = ?3
               AND m.key BETWEEN ?4 AND ?5
             ORDER BY m.key",
        )?;
        let mut rows = statement.query(params![
            session.provider_id,
            session.source,
            session.session_id,
            message_index.saturating_sub(2),
            message_index.saturating_add(2),
        ])?;
        let mut result = json!({"messages": []});
        while let Some(row) = rows.next()? {
            result["title"] = row.get::<_, String>(0)?.into();
            result["project"] = row.get::<_, String>(1)?.into();
            result["messages"].as_array_mut().unwrap().push(json!({
                "message_index": row.get::<_, i64>(2)?,
                "role": row.get::<_, String>(3)?,
                "text": row.get::<_, String>(4)?,
                "truncated": row.get::<_, bool>(5)?,
            }));
        }
        result["session"] = json!({
            "provider_id": session.provider_id,
            "source": session.source,
            "session_id": session.session_id,
        });
        Ok(result)
    }
}

impl Store {
    pub fn has_imported_history(&self) -> PResult<bool> {
        let Some(archive) = Archive::open(self.imported_history_path())? else {
            return Ok(false);
        };
        Ok(archive.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM agent_imported_sessions)",
            [],
            |row| row.get(0),
        )?)
    }

    pub fn lookup_imported_history(&self, run: &str, lookup: Lookup) -> PResult<Value> {
        self.board_transaction(|tx| {
            crate::board::active_scope(tx, run)?;
            Ok(())
        })?;
        let archive = Archive::open(self.imported_history_path())?;
        match (lookup.query, lookup.session, lookup.message_index) {
            (Some(query), None, None)
                if !query.trim().is_empty()
                    && query.len() <= 512
                    && lookup
                        .project
                        .as_ref()
                        .is_none_or(|project| project.len() <= 4096) =>
            {
                archive.map_or_else(
                    || Ok(json!({"matches": []})),
                    |archive| archive.search(query.trim(), lookup.project.as_deref()),
                )
            }
            (None, Some(session), Some(index)) if lookup.project.is_none() => archive.map_or_else(
                || Ok(json!({"messages": []})),
                |archive| archive.read(session, index),
            ),
            _ => Err(fault(400, "invalid_imported_history_lookup")),
        }
    }
}
