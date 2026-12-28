use super::*;
use rusqlite::Transaction;

type Rows = Vec<(String, String)>;

#[derive(PartialEq, Eq)]
pub struct WorkshopRecordSnapshot {
    pub stored: Rows,
    pub local: Rows,
    pub settings: Rows,
}

pub enum WorkshopRecordWrite<'a> {
    RecordOnly,
    Policy {
        section: &'a str,
        body: String,
    },
    DeleteDocument(&'a str),
    SaveDocument {
        id: &'a str,
        name: &'a str,
        text: &'a str,
    },
    DeleteMemory {
        id: &'a str,
        user: bool,
        scope: &'a str,
    },
    SaveMemory {
        id: &'a str,
        kind: &'a str,
        scope: &'a str,
        name: &'a str,
        text: &'a str,
        observed: i64,
        expires: Option<i64>,
        corrected: i64,
    },
    Preset {
        preset: &'a str,
        instructions: &'a str,
    },
}

pub struct WorkshopRecordUpdate<'a> {
    pub key: &'a str,
    pub body: String,
    pub write: WorkshopRecordWrite<'a>,
}

fn stored_records(tx: &Transaction<'_>, workshop: &str) -> PResult<Rows> {
    let mut query = tx.prepare(
        "SELECT key,body FROM workshop_records
         WHERE workshop=? AND key NOT LIKE 'options/%' ORDER BY key",
    )?;
    Ok(query
        .query_map([workshop], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<Result<_, _>>()?)
}

fn record_snapshot(tx: &Transaction<'_>, workshop: &str) -> PResult<WorkshopRecordSnapshot> {
    let mut query = tx.prepare(
            "SELECT 'doc/'||id,json_object('name',name,'text',text) FROM colony_memory_documents
             UNION ALL SELECT 'pref/'||id,json_object('name',name,'text',text,'scope',scope,
                'observed',observed_at,'expires',expires_at,'corrected',corrected)
                FROM learned_memory WHERE kind='user' AND text IS NOT NULL
             UNION ALL SELECT 'project/'||lower(scope)||'/'||id,json_object('name',name,'kind',kind,
                'scope',scope,'text',text,'observed',observed_at,'expires',expires_at,'corrected',corrected)
                FROM learned_memory WHERE kind IN ('procedure','failure') AND text IS NOT NULL
                  AND scope!='*' AND instr(scope,'/')=0 AND instr(text,'/')=0
             UNION ALL SELECT key,json_quote(json_extract(value,'$.instructions'))
                FROM settings WHERE key LIKE 'preset-configuration:%' ORDER BY 1,2",
    )?;
    let mut settings = crate::repositories::settings::load_rows(tx)?;
    settings.sort_unstable();
    Ok(WorkshopRecordSnapshot {
        stored: stored_records(tx, workshop)?,
        local: query
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<Result<_, _>>()?,
        settings,
    })
}

fn write_record(
    tx: &Transaction<'_>,
    key: &str,
    write: WorkshopRecordWrite<'_>,
    at: i64,
) -> PResult<bool> {
    match write {
        WorkshopRecordWrite::RecordOnly => {}
        WorkshopRecordWrite::Policy { section, body } => {
            crate::repositories::settings::upsert_setting(tx, section, &body, at)?;
        }
        WorkshopRecordWrite::DeleteDocument(id) => {
            tx.execute("DELETE FROM colony_memory_documents WHERE id=?", [id])?;
        }
        WorkshopRecordWrite::SaveDocument { id, name, text } => {
            let fits: bool = tx.query_row(
                "SELECT count(*)<32
                    AND coalesce(sum(length(cast(text AS blob))+length(cast(name AS blob))),0)+?<=32768
                    AND count(*) FILTER(WHERE name=? COLLATE NOCASE)=0
                 FROM colony_memory_documents WHERE id<>?",
                params![name.len() + text.len(), name, id],
                |row| row.get(0),
            )?;
            if !fits {
                return Ok(false);
            }
            tx.execute(
                "INSERT INTO colony_memory_documents(id,name,text) VALUES(?,?,?)
                 ON CONFLICT(id) DO UPDATE SET name=excluded.name,text=excluded.text,
                    revision=revision+1",
                params![id, name, text],
            )?;
        }
        WorkshopRecordWrite::DeleteMemory { id, user, scope } => {
            tx.execute(
                "UPDATE learned_memory SET kind=NULL,name=NULL,text=NULL,scope=NULL,evidence=NULL,
                    observed_at=NULL,expires_at=NULL,source_run=NULL,revision=revision+1
                 WHERE id=? AND ((? AND kind='user') OR
                    (NOT ? AND kind IN ('procedure','failure') AND lower(scope)=?))",
                params![id, user, user, scope],
            )?;
        }
        WorkshopRecordWrite::SaveMemory {
            id,
            kind,
            scope,
            name,
            text,
            observed,
            expires,
            corrected,
        } => {
            return Ok(tx.execute(
                "INSERT INTO learned_memory(id,kind,scope,name,text,observed_at,expires_at,corrected)
                 VALUES(?,?,?,?,?,?,?,?) ON CONFLICT(id) DO UPDATE SET scope=excluded.scope,
                 name=excluded.name,text=excluded.text,observed_at=excluded.observed_at,
                 expires_at=excluded.expires_at,corrected=excluded.corrected,revision=revision+1
                 WHERE kind=excluded.kind AND (kind='user' OR scope=excluded.scope)",
                params![id, kind, scope, name, text, observed, expires, corrected],
            )? > 0);
        }
        WorkshopRecordWrite::Preset {
            preset,
            instructions,
        } => {
            return Ok(tx.execute(
                "INSERT INTO settings(key,value,updated_at)
                 SELECT ?1,json_object('instructions',?2,'agent_only',json('false')),?3
                 WHERE EXISTS(SELECT 1 FROM presets WHERE name||'@'||version=?4 AND retired=0)
                 ON CONFLICT(key) DO UPDATE SET value=json_set(settings.value,
                     '$.instructions',?2),updated_at=?3",
                params![key, instructions, at, preset],
            )? > 0);
        }
    }
    Ok(true)
}

impl Database {
    pub fn workshop_record_snapshot(&self, workshop: &str) -> PResult<WorkshopRecordSnapshot> {
        self.transaction(|tx| record_snapshot(tx, workshop))
    }

    pub fn merge_workshop_records(
        &self,
        workshop: &str,
        expected: &WorkshopRecordSnapshot,
        updates: Vec<WorkshopRecordUpdate<'_>>,
        at: i64,
    ) -> PResult<Option<Rows>> {
        if updates.is_empty() {
            return Ok(Some(expected.stored.clone()));
        }
        self.immediate_transaction(|tx| {
            if record_snapshot(tx, workshop)? != *expected {
                return Ok(None);
            }
            for update in updates {
                if write_record(tx, update.key, update.write, at)? {
                    tx.execute(
                        "INSERT INTO workshop_records(workshop,key,body) VALUES(?,?,?)
                         ON CONFLICT(workshop,key) DO UPDATE SET body=excluded.body",
                        params![workshop, update.key, update.body],
                    )?;
                }
            }
            Ok(Some(stored_records(tx, workshop)?))
        })
    }

    pub fn missing_preset_definition(&self, name: &str, version: &str) -> PResult<bool> {
        let connection = self.lock()?;
        Ok(connection.query_row(
            "SELECT NOT EXISTS(SELECT 1 FROM presets WHERE name=? AND version=?)",
            params![name, version],
            |row| row.get(0),
        )?)
    }
}
