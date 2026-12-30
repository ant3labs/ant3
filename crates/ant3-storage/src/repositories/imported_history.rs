//! Persistence and search for external agent conversation history imported into the kernel.
use crate::{Database, PResult};
use rusqlite::{OptionalExtension as _, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeSet;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ImportedSessionSummary {
    pub source: String,
    pub id: String,
    pub project: String,
    pub title: String,
}

#[derive(Clone, Debug, Deserialize)]
pub struct ImportSessionRecord {
    pub provider_id: String,
    pub source: String,
    pub id: String,
    pub project: String,
    pub modified_at: i64,
    pub title: String,
    pub messages: String,
}

impl Database {
    pub fn has_imported_history(&self) -> PResult<bool> {
        let connection = self.lock()?;
        Ok(connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM agent_imported_sessions)",
            [],
            |row| row.get(0),
        )?)
    }

    pub fn search_imported_history(&self, query: &str, project: Option<&str>) -> PResult<Value> {
        let connection = self.lock()?;
        let mut statement = connection.prepare(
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
        Ok(json!({"matches": rows.collect::<rusqlite::Result<Vec<_>>>()?}))
    }

    pub fn read_imported_history(
        &self,
        provider_id: &str,
        source: &str,
        session_id: &str,
        message_index: u32,
    ) -> PResult<Value> {
        let connection = self.lock()?;
        let mut statement = connection.prepare(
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
        result["session"] =
            json!({"provider_id":provider_id,"source":source,"session_id":session_id});
        Ok(result)
    }

    pub fn imported_session_keys(&self, provider: &str) -> PResult<BTreeSet<(String, String)>> {
        let connection = self.lock()?;
        let mut statement = connection.prepare(
            "SELECT source,session_id FROM agent_imported_sessions WHERE provider_id IN (?1,'')",
        )?;
        Ok(statement
            .query_map([provider], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?)
    }

    pub fn insert_imported_sessions(&self, sessions: &[ImportSessionRecord]) -> PResult<usize> {
        self.immediate_transaction(|tx| {
            let mut stmt = tx.prepare(
                "INSERT INTO agent_imported_sessions
                     (source, session_id, project, modified_at, title, messages, provider_id)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                 ON CONFLICT(provider_id, source, session_id) DO NOTHING",
            )?;
            let mut inserted = 0usize;
            for s in sessions {
                let changed = stmt.execute(params![
                    s.source,
                    s.id,
                    s.project,
                    s.modified_at,
                    s.title,
                    s.messages,
                    s.provider_id,
                ])?;
                if changed > 0 {
                    inserted += 1;
                }
            }
            Ok(inserted)
        })
    }

    pub fn imported_sessions(
        &self,
        provider: &str,
        source: &str,
    ) -> PResult<Vec<ImportedSessionSummary>> {
        let connection = self.lock()?;
        let mut statement = connection.prepare(
            "SELECT source,session_id,project,title FROM agent_imported_sessions AS session
             WHERE source=?1 AND provider_id IN (?2,'')
               AND (provider_id=?2 OR NOT EXISTS(
                   SELECT 1 FROM agent_imported_sessions AS specific
                   WHERE specific.source=session.source AND specific.session_id=session.session_id
                     AND specific.provider_id=?2))
             ORDER BY modified_at DESC",
        )?;
        Ok(statement
            .query_map(params![source, provider], |row| {
                Ok(ImportedSessionSummary {
                    source: row.get(0)?,
                    id: row.get(1)?,
                    project: row.get(2)?,
                    title: row.get(3)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?)
    }

    pub fn imported_session_messages(
        &self,
        provider: &str,
        source: &str,
        id: &str,
    ) -> PResult<Option<String>> {
        let connection = self.lock()?;
        Ok(connection
            .query_row(
                "SELECT messages FROM agent_imported_sessions
                 WHERE source=?1 AND session_id=?2 AND provider_id IN (?3,'')
                 ORDER BY provider_id=?3 DESC LIMIT 1",
                params![source, id, provider],
                |row| row.get(0),
            )
            .optional()?)
    }
}
