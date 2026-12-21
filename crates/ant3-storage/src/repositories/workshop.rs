//! Storage-owned persistence for the distributed workshop adapter.
//!
//! Workshop coordination is an application concern, while the durable command
//! log and its SQLite representation belong to Storage.  The API in this file
//! deliberately returns values and domain-neutral records so callers never
//! need a connection, transaction, or SQL statement.

use crate::{Database, PResult};
use rusqlite::{OptionalExtension as _, params};
use sha2::{Digest as _, Sha256};

pub type WorkshopExperience = (String, String, u32, u32, i64);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommandOwner {
    pub fingerprint: String,
    pub owner: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkshopCheckpointRecord {
    pub fingerprint: String,
    pub body: String,
}

pub struct WorkshopCheckpointInsert<'a> {
    pub workshop: &'a str,
    pub key: &'a str,
    pub run: &'a str,
    pub fingerprint: &'a str,
    pub target: &'a str,
    pub expires: i64,
    pub body: &'a str,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkshopTerminalRun {
    pub agent: String,
    pub report: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkshopLineageRecord {
    pub task: String,
    pub agent: String,
    pub previous_run: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkshopPlacement {
    pub run_id: String,
    pub worker_id: String,
    pub generation: i64,
    pub remote: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkshopOfferRecord {
    pub root: String,
    pub members: String,
    pub input: String,
    pub expires: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkshopParticipationRecord {
    pub task: String,
    pub root: String,
    pub members: String,
    pub expires: i64,
}

pub struct WorkshopChunkKey<'a> {
    pub workshop: &'a str,
    pub artifact: &'a str,
    pub digest: &'a str,
    pub offset: usize,
}

#[derive(Clone, Debug)]
pub struct WorkshopMessage {
    pub seq: i64,
    pub at: i64,
    pub body: String,
}

pub struct WorkshopKnowledgeRow<'a> {
    pub topic: &'a str,
    pub aspect: &'a str,
    pub body: &'a str,
    pub seen: i64,
}

#[derive(Clone, Debug)]
pub struct WorkshopSettlementRow {
    pub root: String,
    pub task: String,
    pub instance: Option<String>,
    pub run: Option<String>,
    pub state: String,
    pub output: Option<String>,
    pub title: String,
}

#[derive(Clone, Debug)]
pub struct WorkshopActivityRow {
    pub seq: i64,
    pub at: i64,
    pub root: String,
    pub task: String,
    pub run: String,
    pub instance: String,
    pub preset: String,
    pub kind: String,
    pub body: String,
}

impl Database {
    pub fn save_workshop_permission_ceiling(&self, peer: &str, body: &str, at: i64) -> PResult<()> {
        self.immediate_transaction(|tx| {
            tx.execute(
                "INSERT INTO settings(key,value,updated_at) VALUES(?,?,?)
                 ON CONFLICT(key) DO UPDATE SET value=excluded.value,
                    updated_at=excluded.updated_at WHERE settings.value!=excluded.value",
                params![format!("workshop-ceiling:{peer}"), body, at],
            )?;
            Ok(())
        })
    }

    pub fn replace_workshop_experience(
        &self,
        device: &str,
        rows: &[(String, String, u32, u32, i64)],
    ) -> PResult<()> {
        self.immediate_transaction(|tx| {
            tx.execute("DELETE FROM workshop_experience WHERE device=?", [device])?;
            for (name, version, wins, losses, spent) in rows {
                tx.execute(
                    "INSERT INTO workshop_experience VALUES(?,?,?,?,?,?)",
                    params![device, name, version, wins, losses, (*spent).max(0)],
                )?;
            }
            Ok(())
        })
    }

    pub fn import_workshop_chat_message(
        &self,
        workshop: &str,
        peer: &str,
        seq: i64,
        at: i64,
        body: &str,
        reply_seq: Option<i64>,
    ) -> PResult<bool> {
        self.immediate_transaction(|tx| {
            if tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM workshop_chat WHERE workshop=? AND peer=? AND seq=?)",
                params![workshop, peer, seq],
                |row| row.get::<_, bool>(0),
            )? {
                return Ok(false);
            }
            let local_reply = reply_seq
                .map(|reply| {
                    tx.query_row(
                        "SELECT local_seq FROM workshop_chat WHERE workshop=? AND peer=? AND seq=?",
                        params![workshop, peer, reply],
                        |row| row.get::<_, i64>(0),
                    )
                    .optional()
                })
                .transpose()?
                .flatten();
            let mut message: serde_json::Value = serde_json::from_str(body)?;
            message["reply_to"] = serde_json::json!(local_reply);
            message["source_device"] = serde_json::json!(peer);
            tx.execute(
                "INSERT INTO events(kind,subject,body,at) VALUES('chat.message',?,?,?)",
                params![format!("workshop:{peer}:{seq}"), message.to_string(), at],
            )?;
            tx.execute(
                "INSERT INTO workshop_chat VALUES(?,?,?,?)",
                params![workshop, peer, seq, tx.last_insert_rowid()],
            )?;
            Ok(true)
        })
    }

    pub fn save_workshop_mirror(
        &self,
        workshop: &str,
        peer: &str,
        version: i64,
        body: &str,
    ) -> PResult<()> {
        self.immediate_transaction(|tx| {
            tx.execute(
                "INSERT INTO workshop_mirrors VALUES(?,?,?,?)
                 ON CONFLICT(workshop,peer) DO UPDATE SET version=excluded.version,
                    body=excluded.body",
                params![workshop, peer, version, body],
            )?;
            Ok(())
        })
    }

    pub fn workshop_records(&self, workshop: &str) -> PResult<Vec<(String, String)>> {
        let connection = self.lock()?;
        let mut statement = connection.prepare(
            "SELECT key,body FROM workshop_records
             WHERE workshop=? AND key NOT LIKE 'options/%'",
        )?;
        Ok(statement
            .query_map([workshop], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<Result<Vec<_>, _>>()?)
    }

    pub fn workshop_current_records(&self) -> PResult<Vec<(String, String)>> {
        let connection = self.lock()?;
        let mut statement = connection.prepare(
            "SELECT 'doc/'||id,json_object('name',name,'text',text) FROM colony_memory_documents
             UNION ALL SELECT 'pref/'||id,json_object('name',name,'text',text,'scope',scope,
                'observed',observed_at,'expires',expires_at,'corrected',corrected)
                FROM learned_memory WHERE kind='user' AND text IS NOT NULL
             UNION ALL SELECT 'project/'||lower(scope)||'/'||id,json_object('name',name,'kind',kind,
                'scope',scope,'text',text,'observed',observed_at,'expires',expires_at,'corrected',corrected)
                FROM learned_memory WHERE kind IN ('procedure','failure') AND text IS NOT NULL
                  AND scope!='*' AND instr(scope,'/')=0 AND instr(text,'/')=0
             UNION ALL SELECT key,json_quote(json_extract(value,'$.instructions'))
                FROM settings WHERE key LIKE 'preset-configuration:%'",
        )?;
        Ok(statement
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<Result<Vec<_>, _>>()?)
    }

    pub fn save_workshop_record(&self, workshop: &str, key: &str, body: &str) -> PResult<()> {
        self.immediate_transaction(|tx| {
            tx.execute(
                "INSERT INTO workshop_records VALUES(?,?,?)
                 ON CONFLICT(workshop,key) DO UPDATE SET body=excluded.body",
                params![workshop, key, body],
            )?;
            Ok(())
        })
    }

    pub fn delete_colony_memory_document(&self, id: &str) -> PResult<()> {
        self.immediate_transaction(|tx| {
            tx.execute("DELETE FROM colony_memory_documents WHERE id=?", [id])?;
            Ok(())
        })
    }

    pub fn colony_memory_document_fits(
        &self,
        id: &str,
        name: &str,
        additional_bytes: usize,
    ) -> PResult<bool> {
        let connection = self.lock()?;
        Ok(connection.query_row(
            "SELECT count(*)<32
                AND coalesce(sum(length(cast(text AS blob))+length(cast(name AS blob))),0)+?<=32768
                AND count(*) FILTER(WHERE name=? COLLATE NOCASE)=0
             FROM colony_memory_documents WHERE id<>?",
            params![additional_bytes, name, id],
            |row| row.get(0),
        )?)
    }

    pub fn upsert_colony_memory_document(&self, id: &str, name: &str, text: &str) -> PResult<()> {
        self.immediate_transaction(|tx| {
            tx.execute(
                "INSERT INTO colony_memory_documents(id,name,text) VALUES(?,?,?)
                 ON CONFLICT(id) DO UPDATE SET name=excluded.name,text=excluded.text,
                    revision=revision+1",
                params![id, name, text],
            )?;
            Ok(())
        })
    }

    pub fn clear_learned_memory(
        &self,
        id: &str,
        user_kind: bool,
        scope: &str,
    ) -> PResult<()> {
        self.immediate_transaction(|tx| {
            tx.execute(
                "UPDATE learned_memory SET kind=NULL,name=NULL,text=NULL,scope=NULL,evidence=NULL,
                    observed_at=NULL,expires_at=NULL,source_run=NULL,revision=revision+1
                 WHERE id=? AND ((? AND kind='user') OR
                    (NOT ? AND kind IN ('procedure','failure') AND lower(scope)=?))",
                params![id, user_kind, user_kind, scope],
            )?;
            Ok(())
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub fn upsert_learned_memory(
        &self,
        id: &str,
        kind: &str,
        scope: &str,
        name: &str,
        text: &str,
        observed: i64,
        expires: Option<i64>,
        corrected: i64,
    ) -> PResult<bool> {
        self.immediate_transaction(|tx| {
            let changed = tx.execute(
                "INSERT INTO learned_memory(id,kind,scope,name,text,observed_at,expires_at,corrected)
                 VALUES(?,?,?,?,?,?,?,?) ON CONFLICT(id) DO UPDATE SET scope=excluded.scope,
                 name=excluded.name,text=excluded.text,observed_at=excluded.observed_at,
                 expires_at=excluded.expires_at,corrected=excluded.corrected,revision=revision+1
                 WHERE kind=excluded.kind AND (kind='user' OR scope=excluded.scope)",
                params![id, kind, scope, name, text, observed, expires, corrected],
            )?;
            Ok(changed > 0)
        })
    }

    pub fn save_preset_configuration(
        &self,
        key: &str,
        instructions: &str,
        preset: &str,
        at: i64,
    ) -> PResult<bool> {
        self.immediate_transaction(|tx| {
            let changed = tx.execute(
                "INSERT INTO settings(key,value,updated_at)
                 SELECT ?1,json_object('instructions',?2,'agent_only',json('false')),?3
                 WHERE EXISTS(SELECT 1 FROM presets
                     WHERE name||'@'||version=?4 AND retired=0)
                 ON CONFLICT(key) DO UPDATE SET value=json_set(settings.value,
                     '$.instructions',?2),updated_at=?3",
                params![key, instructions, at, preset],
            )?;
            Ok(changed > 0)
        })
    }

    pub fn workshop_settlement_rows(&self, workshop: &str) -> PResult<Vec<WorkshopSettlementRow>> {
        let connection = self.lock()?;
        let mut statement = connection.prepare(
            "SELECT p.root,t.id,t.instance_id,t.run_id,t.state,
                    json_extract(t.result,'$.output'),t.title
             FROM workshop_participation p JOIN board_tasks t ON t.id=p.task
             WHERE p.workshop=? AND p.sent=0
               AND t.state IN ('completed','cancelled','failed','interrupted')",
        )?;
        Ok(statement
            .query_map([workshop], |row| {
                Ok(WorkshopSettlementRow {
                    root: row.get(0)?,
                    task: row.get(1)?,
                    instance: row.get(2)?,
                    run: row.get(3)?,
                    state: row.get(4)?,
                    output: row.get(5)?,
                    title: row.get(6)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?)
    }

    pub fn workshop_model_started(&self, run: &str) -> PResult<Option<String>> {
        let connection = self.lock()?;
        Ok(connection
            .query_row(
                "SELECT json_extract(body,'$.data.model') FROM events
                 WHERE kind='execution.model_started' AND subject=?
                 ORDER BY seq DESC LIMIT 1",
                [run],
                |row| row.get(0),
            )
            .optional()?
            .flatten())
    }

    pub fn workshop_lineage_agent(&self, workshop: &str, task: &str) -> PResult<Option<String>> {
        let connection = self.lock()?;
        Ok(connection
            .query_row(
                "SELECT agent FROM workshop_lineage WHERE workshop=? AND task=?",
                params![workshop, task],
                |row| row.get(0),
            )
            .optional()?)
    }

    pub fn mark_workshop_participation_sent(&self, workshop: &str, root: &str) -> PResult<()> {
        self.immediate_transaction(|tx| {
            tx.execute(
                "UPDATE workshop_participation SET sent=1 WHERE workshop=? AND root=?",
                params![workshop, root],
            )?;
            Ok(())
        })
    }

    pub fn record_workshop_settlement(
        &self,
        workshop: &str,
        root: &str,
        subject: &str,
        body: &str,
        at: i64,
    ) -> PResult<()> {
        self.immediate_transaction(|tx| {
            tx.execute(
                "INSERT INTO events(kind,subject,body,at) VALUES('chat.message',?,?,?)",
                params![subject, body, at],
            )?;
            tx.execute(
                "UPDATE workshop_participation SET sent=1 WHERE workshop=? AND root=?",
                params![workshop, root],
            )?;
            Ok(())
        })
    }

    pub fn workshop_root_participation_exists(&self, workshop: &str, task: &str) -> PResult<bool> {
        let connection = self.lock()?;
        Ok(connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM workshop_participation
             WHERE workshop=? AND task=? AND root=task)",
            params![workshop, task],
            |row| row.get(0),
        )?)
    }

    pub fn workshop_activity_rows(
        &self,
        workshop: &str,
        after: i64,
        peer: &str,
    ) -> PResult<Vec<WorkshopActivityRow>> {
        let connection = self.lock()?;
        let mut statement = connection.prepare(
            "SELECT e.seq,e.at,p.root,p.task,m.run_id,m.instance_id,i.preset_name,e.kind,e.body
             FROM workshop_participation p JOIN board_members m ON m.task_id=p.task
             JOIN board_tasks t ON t.id=p.task JOIN instances i ON i.id=m.instance_id
             JOIN events e ON e.subject IN (p.task,m.run_id)
             WHERE p.workshop=? AND p.root!=p.task AND e.seq>?
               AND EXISTS (SELECT 1 FROM json_each(p.members) WHERE value=?)
               AND e.kind IN ('board.task_claimed','board.task_settled','board.progress_updated',
                              'execution.tool_started','execution.tool_completed','execution.model_started')
               AND (e.subject=m.run_id OR json_extract(e.body,'$.run_id')=m.run_id
                    OR (e.kind='board.task_settled' AND t.run_id=m.run_id))
             ORDER BY e.seq LIMIT 64",
        )?;
        Ok(statement
            .query_map(params![workshop, after, peer], |row| {
                Ok(WorkshopActivityRow {
                    seq: row.get(0)?,
                    at: row.get(1)?,
                    root: row.get(2)?,
                    task: row.get(3)?,
                    run: row.get(4)?,
                    instance: row.get(5)?,
                    preset: row.get(6)?,
                    kind: row.get(7)?,
                    body: row.get(8)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?)
    }

    pub fn import_workshop_activity(
        &self,
        workshop: &str,
        peer: &str,
        root: &str,
        seq: i64,
        at: i64,
        body: &str,
    ) -> PResult<bool> {
        self.immediate_transaction(|tx| {
            if tx.execute(
                "INSERT INTO workshop_activity_cursor(workshop,peer,seq)
                 VALUES(?,?,?) ON CONFLICT(workshop,peer) DO UPDATE SET seq=excluded.seq
                 WHERE excluded.seq>workshop_activity_cursor.seq",
                params![workshop, peer, seq],
            )? == 0 {
                return Ok(false);
            }
            tx.execute(
                "INSERT INTO events(kind,subject,body,at)
                 SELECT 'workshop.activity',p.root,?,? FROM workshop_participation p
                 WHERE p.workshop=? AND p.root=? AND p.task=p.root
                   AND EXISTS (SELECT 1 FROM json_each(p.members) WHERE value=?)",
                params![body, at, workshop, root, peer],
            )?;
            Ok(true)
        })
    }
    pub fn replace_workshop_knowledge(
        &self,
        workshop: &str,
        peer: &str,
        rows: &[WorkshopKnowledgeRow<'_>],
    ) -> PResult<()> {
        self.immediate_transaction(|tx| {
            tx.execute(
                "DELETE FROM workshop_knowledge WHERE workshop=? AND peer=?",
                params![workshop, peer],
            )?;
            for row in rows {
                tx.execute(
                    "INSERT OR REPLACE INTO workshop_knowledge
                     VALUES(?,?,?,?,?,?)",
                    params![workshop, peer, row.topic, row.aspect, row.body, row.seen],
                )?;
            }
            Ok(())
        })
    }

    pub fn workshop_snapshot_version(&self) -> PResult<i64> {
        let connection = self.lock()?;
        Ok(connection.query_row(
            "SELECT coalesce(max(seq),0) FROM events",
            [],
            |row| row.get(0),
        )?)
    }

    pub fn workshop_messages_after(&self, after: i64) -> PResult<Vec<WorkshopMessage>> {
        let connection = self.lock()?;
        let mut statement = connection.prepare(
            "SELECT seq,at,body FROM events e
             WHERE seq>? AND kind='chat.message'
               AND NOT EXISTS(SELECT 1 FROM workshop_chat WHERE local_seq=e.seq)
             ORDER BY seq LIMIT 64",
        )?;
        Ok(statement
            .query_map([after], |row| {
                Ok(WorkshopMessage {
                    seq: row.get(0)?,
                    at: row.get(1)?,
                    body: row.get(2)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?)
    }

    pub fn workshop_public_presets(&self) -> PResult<Vec<String>> {
        let connection = self.lock()?;
        let mut statement = connection.prepare(
            "SELECT body FROM presets WHERE retired=0
             AND name NOT IN ('default-ant','queen-ant','soldier-ant','worker-ant')",
        )?;
        Ok(statement
            .query_map([], |row| row.get(0))?
            .collect::<Result<Vec<_>, _>>()?)
    }

    pub fn workshop_experience(&self) -> PResult<Vec<WorkshopExperience>> {
        let connection = self.lock()?;
        let mut statement = connection.prepare(
            "SELECT preset_name,preset_version,successes,failures,energy_spent
             FROM preset_experience",
        )?;
        Ok(statement
            .query_map([], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?))
            })?
            .collect::<Result<Vec<_>, _>>()?)
    }

    pub fn workshop_chat_cursor(&self, workshop: &str, peer: &str) -> PResult<i64> {
        let connection = self.lock()?;
        Ok(connection.query_row(
            "SELECT coalesce(max(seq),0) FROM workshop_chat WHERE workshop=? AND peer=?",
            params![workshop, peer],
            |row| row.get(0),
        )?)
    }

    pub fn workshop_activity_cursor(&self, workshop: &str, peer: &str) -> PResult<i64> {
        let connection = self.lock()?;
        Ok(connection
            .query_row(
                "SELECT seq FROM workshop_activity_cursor WHERE workshop=? AND peer=?",
                params![workshop, peer],
                |row| row.get(0),
            )
            .optional()?
            .unwrap_or(0))
    }

    pub fn missing_preset_definition(&self, name: &str, version: &str) -> PResult<bool> {
        let connection = self.lock()?;
        Ok(connection.query_row(
            "SELECT NOT EXISTS(SELECT 1 FROM presets WHERE name=? AND version=?)",
            params![name, version],
            |row| row.get(0),
        )?)
    }
    pub fn save_workshop_membership(&self, body: &str) -> PResult<()> {
        self.immediate_transaction(|tx| {
            tx.execute(
                "INSERT INTO workshop_membership VALUES(1,?)
                 ON CONFLICT(id) DO UPDATE SET body=excluded.body",
                [body],
            )?;
            Ok(())
        })
    }

    pub fn clear_workshop_membership(&self) -> PResult<()> {
        self.immediate_transaction(|tx| {
            tx.execute("DELETE FROM settings WHERE key LIKE 'workshop-ceiling:%'", [])?;
            tx.execute("DELETE FROM workshop_membership WHERE id=1", [])?;
            Ok(())
        })
    }

    pub fn next_workshop_artifact(&self, workshop: &str, device: &str) -> PResult<Option<String>> {
        let connection = self.lock()?;
        let mut statement = connection.prepare(
            "SELECT f.value FROM workshop_mirrors m
             JOIN json_each(m.body,'$.artifacts') f
             JOIN json_each(m.body,'$.tasks') t
               ON json_extract(f.value,'$.root_id')=json_extract(t.value,'$.id')
             WHERE m.workshop=? AND json_extract(t.value,'$.state')='completed'
               AND json_extract(f.value,'$.source_state')='completed'
               AND (EXISTS (SELECT 1 FROM workshop_participation p,json_each(p.members) member
                    WHERE p.workshop=m.workshop AND p.root=p.task
                      AND p.root=json_extract(t.value,'$.participation_root') AND member.value=m.peer)
                    OR (json_extract(t.value,'$.review_state')='accepted'
                        AND json_extract(t.value,'$.colony_progress.total')>0
                        AND EXISTS (SELECT 1 FROM json_each(m.body,'$.tasks') contribution
                            WHERE json_extract(contribution.value,'$.root_id')=json_extract(t.value,'$.id')
                              AND json_extract(contribution.value,'$.execution_device')=?)))
               AND NOT EXISTS (SELECT 1 FROM workshop_replicas r
                    WHERE r.workshop=m.workshop
                      AND r.artifact=json_extract(f.value,'$.id')
                      AND r.digest=json_extract(f.value,'$.digest'))
             ORDER BY json_extract(f.value,'$.created_at') DESC LIMIT 32",
        )?;
        for row in statement.query_map(params![workshop, device], |row| row.get::<_, String>(0))? {
            let item: serde_json::Value = serde_json::from_str(&row?)?;
            if let Some(id) = item["id"].as_str()
                && ant3_domain::id_suffix(id, "").is_some()
            {
                return Ok(Some(id.to_owned()));
            }
        }
        Ok(None)
    }

    pub fn workspace_artifact_chunk(
        &self,
        artifact: &str,
        digest: &str,
        offset: usize,
        chunk_size: usize,
    ) -> PResult<Vec<u8>> {
        let connection = self.lock()?;
        let row: i64 = connection
            .query_row(
                "SELECT rowid FROM workspace_artifacts WHERE id=? AND digest=?",
                params![artifact, digest],
                |row| row.get(0),
            )
            .optional()?
            .ok_or_else(|| crate::fault(404, "workspace_artifact_not_found"))?;
        let content = connection.blob_open("main", "workspace_artifacts", "content", row, true)?;
        if offset >= content.len() {
            return Err(crate::fault(416, "invalid_artifact_offset"));
        }
        let mut bytes = vec![0; chunk_size.min(content.len() - offset)];
        content.read_at_exact(&mut bytes, offset)?;
        Ok(bytes)
    }

    pub fn cached_workshop_chunk(&self, key: &WorkshopChunkKey<'_>) -> PResult<Option<Vec<u8>>> {
        self.immediate_transaction(|tx| {
            let row = tx
                .query_row(
                    "SELECT c.body,h.checksum FROM workshop_chunks c
                     LEFT JOIN workshop_chunk_hashes h USING(workshop,artifact,digest,offset)
                     WHERE c.workshop=? AND c.artifact=? AND c.digest=? AND c.offset=?",
                    params![key.workshop, key.artifact, key.digest, key.offset],
                    |row| Ok((row.get::<_, Vec<u8>>(0)?, row.get::<_, Option<String>>(1)?)),
                )
                .optional()?;
            let Some((data, expected)) = row else { return Ok(None) };
            if let Some(expected) = expected
                && format!(
                    "sha256:{}",
                    Sha256::digest(&data)
                        .iter()
                        .map(|byte| format!("{byte:02x}"))
                        .collect::<String>()
                ) != expected
            {
                tx.execute(
                    "DELETE FROM workshop_chunks WHERE workshop=? AND artifact=? AND digest=? AND offset=?",
                    params![key.workshop, key.artifact, key.digest, key.offset],
                )?;
                tx.execute(
                    "DELETE FROM workshop_replicas WHERE workshop=? AND artifact=? AND digest=?",
                    params![key.workshop, key.artifact, key.digest],
                )?;
                return Ok(None);
            }
            Ok(Some(data))
        })
    }

    pub fn save_workshop_chunk(
        &self,
        key: &WorkshopChunkKey<'_>,
        body: &[u8],
        checksum: &str,
    ) -> PResult<()> {
        self.immediate_transaction(|tx| {
            tx.execute(
                "INSERT OR REPLACE INTO workshop_chunks(workshop,artifact,digest,offset,body)
                 VALUES(?,?,?,?,?)",
                params![key.workshop, key.artifact, key.digest, key.offset, body],
            )?;
            tx.execute(
                "INSERT OR REPLACE INTO workshop_chunk_hashes(workshop,artifact,digest,offset,checksum)
                 VALUES(?,?,?,?,?)",
                params![key.workshop, key.artifact, key.digest, key.offset, checksum],
            )?;
            Ok(())
        })
    }

    pub fn discard_workshop_artifact(&self, key: &WorkshopChunkKey<'_>) -> PResult<()> {
        self.immediate_transaction(|tx| {
            tx.execute(
                "DELETE FROM workshop_replicas WHERE workshop=? AND artifact=? AND digest=?",
                params![key.workshop, key.artifact, key.digest],
            )?;
            tx.execute(
                "DELETE FROM workshop_chunks WHERE workshop=? AND artifact=? AND digest=?",
                params![key.workshop, key.artifact, key.digest],
            )?;
            Ok(())
        })
    }

    pub fn save_workshop_replica(
        &self,
        workshop: &str,
        source: &str,
        artifact: &str,
        digest: &str,
        bytes: usize,
        verified_at: i64,
    ) -> PResult<()> {
        self.immediate_transaction(|tx| {
            tx.execute(
                "INSERT OR REPLACE INTO workshop_replicas(workshop,source,artifact,digest,bytes,verified_at)
                 VALUES(?,?,?,?,?,?)",
                params![workshop, source, artifact, digest, bytes, verified_at],
            )?;
            Ok(())
        })
    }
    pub fn workshop_offers(
        &self,
        workshop: &str,
        now: i64,
    ) -> PResult<Vec<WorkshopOfferRecord>> {
        let connection = self.lock()?;
        let mut statement = connection.prepare(
            "SELECT p.root,p.members,p.input,p.expires
             FROM workshop_participation p
             JOIN board_tasks t ON p.task=t.id
             WHERE p.workshop=? AND p.root=p.task AND p.expires>?
               AND t.state NOT IN ('cancelled','failed','interrupted')",
        )?;
        Ok(statement
            .query_map(params![workshop, now], |row| {
                Ok(WorkshopOfferRecord {
                    root: row.get(0)?,
                    members: row.get(1)?,
                    input: row.get(2)?,
                    expires: row.get(3)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?)
    }

    pub fn workshop_participation_exists(&self, workshop: &str, root: &str) -> PResult<bool> {
        let connection = self.lock()?;
        Ok(connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM workshop_participation WHERE workshop=? AND root=?)",
            params![workshop, root],
            |row| row.get(0),
        )?)
    }

    pub fn workshop_participation_records(
        &self,
        workshop: &str,
    ) -> PResult<Vec<WorkshopParticipationRecord>> {
        let connection = self.lock()?;
        let mut statement = connection.prepare(
            "SELECT task,root,members,expires FROM workshop_participation WHERE workshop=?",
        )?;
        Ok(statement
            .query_map([workshop], |row| {
                Ok(WorkshopParticipationRecord {
                    task: row.get(0)?,
                    root: row.get(1)?,
                    members: row.get(2)?,
                    expires: row.get(3)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?)
    }

    pub fn workshop_checkpoint(
        &self,
        workshop: &str,
        key: &str,
        run: &str,
    ) -> PResult<Option<WorkshopCheckpointRecord>> {
        let connection = self.lock()?;
        Ok(connection
            .query_row(
                "SELECT fingerprint,body FROM workshop_successors
                 WHERE workshop=? AND (key=? OR run=?)",
                params![workshop, key, run],
                |row| {
                    Ok(WorkshopCheckpointRecord {
                        fingerprint: row.get(0)?,
                        body: row.get(1)?,
                    })
                },
            )
            .optional()?)
    }

    pub fn terminal_workshop_run(
        &self,
        workshop: &str,
        task: &str,
        run: &str,
    ) -> PResult<Option<WorkshopTerminalRun>> {
        let connection = self.lock()?;
        Ok(connection
            .query_row(
                "SELECT coalesce(l.agent,a.agent_id,t.instance_id),
                        json_object('title',t.title,'state',t.state,
                          'output',json_extract(t.result,'$.output'),
                          'progress',t.progress_message)
                 FROM board_tasks t
                 JOIN runs r ON t.run_id=r.id
                 LEFT JOIN swarm_incarnations a ON a.instance_id=t.instance_id
                 LEFT JOIN workshop_lineage l ON l.task=t.id AND l.workshop=?
                 WHERE t.id=? AND t.run_id=?
                   AND t.state IN ('completed','failed','interrupted')
                   AND r.state IN ('completed','failed','interrupted')",
                params![workshop, task, run],
                |row| {
                    Ok(WorkshopTerminalRun {
                        agent: row.get(0)?,
                        report: row.get(1)?,
                    })
                },
            )
            .optional()?)
    }

    pub fn insert_workshop_checkpoint(&self, checkpoint: &WorkshopCheckpointInsert<'_>) -> PResult<()> {
        self.immediate_transaction(|tx| {
            tx.execute(
                "INSERT INTO workshop_successors(workshop,key,run,fingerprint,target,expires,body)
                 VALUES(?,?,?,?,?,?,?)",
                params![
                    checkpoint.workshop,
                    checkpoint.key,
                    checkpoint.run,
                    checkpoint.fingerprint,
                    checkpoint.target,
                    checkpoint.expires,
                    checkpoint.body
                ],
            )?;
            Ok(())
        })
    }

    pub fn pending_workshop_checkpoints(
        &self,
        workshop: &str,
        target: &str,
        now: i64,
    ) -> PResult<Vec<String>> {
        let connection = self.lock()?;
        let mut statement = connection.prepare(
            "SELECT body FROM workshop_successors WHERE workshop=? AND target=? AND expires>?",
        )?;
        Ok(statement
            .query_map(params![workshop, target, now], |row| row.get(0))?
            .collect::<Result<Vec<_>, _>>()?)
    }

    pub fn workshop_lineage_exists(&self, workshop: &str, previous_run: &str) -> PResult<bool> {
        let connection = self.lock()?;
        Ok(connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM workshop_lineage WHERE workshop=? AND previous_run=?)",
            params![workshop, previous_run],
            |row| row.get(0),
        )?)
    }

    pub fn workshop_lineage(&self, workshop: &str) -> PResult<Vec<WorkshopLineageRecord>> {
        let connection = self.lock()?;
        let mut statement =
            connection.prepare("SELECT task,agent,previous_run FROM workshop_lineage WHERE workshop=?")?;
        Ok(statement
            .query_map([workshop], |row| {
                Ok(WorkshopLineageRecord {
                    task: row.get(0)?,
                    agent: row.get(1)?,
                    previous_run: row.get(2)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?)
    }

    pub fn incarnated_agents(&self) -> PResult<Vec<(String, String)>> {
        let connection = self.lock()?;
        let mut statement =
            connection.prepare("SELECT instance_id,agent_id FROM swarm_incarnations WHERE epoch>1")?;
        Ok(statement
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<Result<Vec<_>, _>>()?)
    }

    pub fn workshop_placements(&self) -> PResult<Vec<WorkshopPlacement>> {
        let connection = self.lock()?;
        let mut statement = connection.prepare(
            "SELECT m.run_id,l.worker_id,l.generation,d.run_id IS NOT NULL
             FROM board_members m
             JOIN run_leases l ON l.run_id=m.run_id
             LEFT JOIN remote_run_dispatches d
               ON d.run_id=l.run_id AND d.generation=l.generation
             WHERE l.dispatched=1",
        )?;
        Ok(statement
            .query_map([], |row| {
                Ok(WorkshopPlacement {
                    run_id: row.get(0)?,
                    worker_id: row.get(1)?,
                    generation: row.get(2)?,
                    remote: row.get(3)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?)
    }

    pub fn prepare_workshop_knowledge(&self) -> PResult<()> {
        self.immediate_transaction(|tx| {
            tx.execute_batch(
                "CREATE TEMP TABLE IF NOT EXISTS workshop_knowledge(
                    workshop TEXT,peer TEXT,topic TEXT,aspect TEXT,body TEXT,seen INTEGER,
                    PRIMARY KEY(workshop,peer,topic,aspect));",
            )?;
            Ok(())
        })
    }

    /// Atomically claim an idempotent workshop command and return its durable
    /// owner.  A retry with the same key is accepted only when its fingerprint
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

    pub fn running_workshop_tasks(&self) -> PResult<usize> {
        let connection = self.lock()?;
        Ok(connection.query_row(
            "SELECT count(*) FROM runs WHERE state IN ('queued','running')",
            [],
            |row| row.get(0),
        )?)
    }

    pub fn workshop_membership_body(&self) -> PResult<Option<String>> {
        let connection = self.lock()?;
        Ok(connection
            .query_row(
                "SELECT body FROM workshop_membership WHERE id=1",
                [],
                |row| row.get(0),
            )
            .optional()?)
    }

    pub fn workshop_mirror(&self, workshop: &str, peer: &str) -> PResult<Option<(i64, String)>> {
        let connection = self.lock()?;
        Ok(connection
            .query_row(
                "SELECT version,body FROM workshop_mirrors WHERE workshop=? AND peer=?",
                params![workshop, peer],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?)
    }

    pub fn cleanup_workshop_ceilings(&self, peer_ids: &[String]) -> PResult<()> {
        self.immediate_transaction(|tx| {
            let keys = tx
                .prepare("SELECT key FROM settings WHERE key LIKE 'workshop-ceiling:%'")?
                .query_map([], |row| row.get::<_, String>(0))?
                .collect::<Result<Vec<_>, _>>()?;
            for key in keys {
                if !peer_ids
                    .iter()
                    .any(|peer| key == format!("workshop-ceiling:{peer}"))
                {
                    tx.execute("DELETE FROM settings WHERE key=?", [key])?;
                }
            }
            Ok(())
        })
    }
}
