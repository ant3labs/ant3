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
    // Multi-device memory/knowledge sync is deferred to `ant3-distributed`;
    // only preset instruction overrides remain in workshop record sync.
    let mut query = tx.prepare(
        "SELECT key,json_quote(json_extract(value,'$.instructions'))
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
        WorkshopRecordWrite::RecordOnly
        | WorkshopRecordWrite::DeleteDocument(_)
        | WorkshopRecordWrite::SaveDocument { .. }
        | WorkshopRecordWrite::DeleteMemory { .. }
        | WorkshopRecordWrite::SaveMemory { .. } => {}
        WorkshopRecordWrite::Policy { section, body } => {
            crate::repositories::settings::upsert_setting(tx, section, &body, at)?;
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
