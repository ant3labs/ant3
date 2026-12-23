use crate::{Database, PResult, error::fault};
use rusqlite::Transaction;
use rusqlite::{OptionalExtension, params};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::io::Write;

#[derive(Clone)]
pub struct BoardRegistry {
    database: Database,
}

impl BoardRegistry {
    pub fn new(database: Database) -> Self {
        Self { database }
    }

    pub fn attachment(&self, task: &str, position: u32) -> PResult<Vec<u8>> {
        let connection = self.database.lock()?;
        connection
            .query_row(
                "SELECT content FROM board_task_attachments WHERE task_id=? AND position=?",
                params![task, position],
                |row| row.get(0),
            )
            .optional()?
            .ok_or_else(|| fault(404, "task_attachment_not_found"))
    }

    pub fn attachment_sources(&self, task: &str) -> PResult<Vec<AttachmentSource>> {
        let connection = self.database.lock()?;
        let mut statement = connection.prepare(
            "SELECT rowid,name,media_type,length(content)
             FROM board_task_attachments WHERE task_id=? ORDER BY position",
        )?;
        statement
            .query_map([task], |row| {
                Ok(AttachmentSource {
                    registry: self.clone(),
                    task: task.to_owned(),
                    rowid: row.get(0)?,
                    name: row.get(1)?,
                    media_type: row.get(2)?,
                    bytes: row.get(3)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()
            .map_err(Into::into)
    }
}

pub struct AttachmentRecord<'a> {
    pub name: &'a str,
    pub media_type: &'a str,
    pub content: &'a [u8],
}

pub fn attachment_usage(tx: &Transaction<'_>, task: &str) -> PResult<(usize, usize)> {
    Ok(tx.query_row(
        "SELECT count(*),coalesce(sum(length(content)),0) FROM board_task_attachments WHERE task_id=?",
        [task],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?)
}

pub fn insert_attachments(
    tx: &Transaction<'_>,
    task: &str,
    count: usize,
    attachments: &[AttachmentRecord<'_>],
) -> PResult<()> {
    for (offset, item) in attachments.iter().enumerate() {
        tx.execute(
            "INSERT INTO board_task_attachments(task_id,position,name,media_type,content) VALUES(?,?,?,?,?)",
            params![task, count + offset, item.name, item.media_type, item.content],
        )?;
    }
    Ok(())
}

pub fn attachment_metadata(
    tx: &Transaction<'_>,
    task: &str,
) -> PResult<Vec<(String, String, usize)>> {
    let mut statement = tx.prepare_cached(
        "SELECT name,media_type,length(content) FROM board_task_attachments WHERE task_id=? ORDER BY position",
    )?;
    statement
        .query_map([task], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(Into::into)
}

pub fn offer_source(
    tx: &Transaction<'_>,
    worker: &str,
    label: &str,
    available_until: i64,
) -> PResult<()> {
    tx.execute(
        "INSERT INTO workshop_sources(worker_id,label,available_until) VALUES(?,?,?)
         ON CONFLICT(worker_id) DO UPDATE SET label=excluded.label,available_until=excluded.available_until",
        params![worker, label, available_until],
    )?;
    Ok(())
}

pub fn evidence_sources(tx: &Transaction<'_>, at: i64) -> PResult<Vec<Value>> {
    let mut statement = tx.prepare(
        "SELECT worker_id,label FROM workshop_sources WHERE available_until>? ORDER BY worker_id",
    )?;
    statement
        .query_map([at], |row| Ok(serde_json::json!({"source": row.get::<_, String>(0)?, "label": row.get::<_, String>(1)?})))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(Into::into)
}

impl crate::Database {
    pub fn offer_source(&self, worker: &str, label: &str, available_until: i64) -> PResult<()> {
        self.immediate_transaction(|tx| offer_source(tx, worker, label, available_until))
    }

    pub fn evidence_sources(&self, at: i64) -> PResult<Vec<Value>> {
        self.transaction(|tx| evidence_sources(tx, at))
    }
}

pub struct PreservedAttachmentRecord<'a> {
    pub task: &'a str,
    pub workshop: &'a str,
    pub artifact: &'a str,
    pub digest: &'a str,
    pub name: &'a str,
    pub media_type: &'a str,
    pub max_bytes: usize,
}

pub fn insert_preserved_attachment(
    tx: &Transaction<'_>,
    record: PreservedAttachmentRecord<'_>,
) -> PResult<()> {
    let PreservedAttachmentRecord {
        task,
        workshop,
        artifact,
        digest,
        name,
        media_type,
        max_bytes,
    } = record;
    let size: usize = tx
        .query_row(
            "SELECT bytes FROM workshop_replicas WHERE workshop=? AND artifact=? AND digest=?",
            params![workshop, artifact, digest],
            |row| row.get(0),
        )
        .optional()?
        .ok_or_else(|| fault(409, "missing_verified_replica"))?;
    if size > max_bytes {
        return Err(fault(413, "task_attachments_limit"));
    }
    tx.execute(
        "INSERT INTO board_task_attachments(task_id,position,name,media_type,content)
         VALUES(?,0,?,?,zeroblob(?))",
        params![task, name, media_type, size],
    )?;
    let mut blob = tx.blob_open(
        "main",
        "board_task_attachments",
        "content",
        tx.last_insert_rowid(),
        false,
    )?;
    let mut statement = tx.prepare(
        "SELECT offset,body FROM workshop_chunks WHERE workshop=? AND artifact=? AND digest=? ORDER BY offset",
    )?;
    let mut rows = statement.query(params![workshop, artifact, digest])?;
    let mut total = 0;
    let mut hash = Sha256::new();
    while let Some(row) = rows.next()? {
        let offset: usize = row.get(0)?;
        let data: Vec<u8> = row.get(1)?;
        if offset != total || data.is_empty() || data.len() > size.saturating_sub(total) {
            return Err(fault(409, "workspace_artifact_integrity"));
        }
        hash.update(&data);
        blob.write_at(&data, offset)?;
        total += data.len();
    }
    let actual = format!(
        "sha256:{}",
        hash.finalize()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>()
    );
    if total != size || actual != digest {
        return Err(fault(409, "workspace_artifact_integrity"));
    }
    blob.close()?;
    Ok(())
}

pub struct AttachmentSource {
    registry: BoardRegistry,
    task: String,
    rowid: i64,
    pub name: String,
    pub media_type: String,
    pub bytes: usize,
}

impl AttachmentSource {
    pub fn copy_to(&self, out: &mut impl Write) -> PResult<String> {
        let mut hash = Sha256::new();
        let mut buffer = vec![0; self.bytes.min(1024 * 1024)];
        let mut offset = 0;
        while offset < self.bytes {
            let size = buffer.len().min(self.bytes - offset);
            {
                let connection = self.registry.database.lock()?;
                let valid: bool = connection.query_row(
                    "SELECT EXISTS(
                        SELECT 1 FROM board_task_attachments
                        WHERE rowid=? AND task_id=? AND length(content)=?
                    )",
                    params![self.rowid, self.task, self.bytes],
                    |row| row.get(0),
                )?;
                if !valid {
                    return Err(fault(409, "attachment_changed"));
                }
                let blob = connection.blob_open(
                    "main",
                    "board_task_attachments",
                    "content",
                    self.rowid,
                    true,
                )?;
                blob.read_at_exact(&mut buffer[..size], offset)?;
            }
            out.write_all(&buffer[..size])
                .map_err(|_| fault(500, "task_attachment_workspace_error"))?;
            hash.update(&buffer[..size]);
            offset += size;
        }
        Ok(hash
            .finalize()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect())
    }
}
