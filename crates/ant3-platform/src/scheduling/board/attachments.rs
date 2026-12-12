use super::PublishInput;
use crate::{domain::*, store::Store};
use rusqlite::{OptionalExtension, Transaction, params};
use serde::Serialize;
use sha2::{Digest, Sha256};

pub use crate::limits::TASK_ATTACHMENT_COUNT as MAX_ATTACHMENTS;
pub use crate::limits::TASK_ATTACHMENT_TOTAL_BYTES as MAX_ATTACHMENT_BYTES;

pub struct AttachmentInput {
    pub name: String,
    pub media_type: String,
    pub content: Vec<u8>,
}

#[derive(Serialize)]
pub(super) struct Metadata {
    name: String,
    media_type: String,
    bytes: usize,
}

pub(super) fn fingerprint(
    input: &PublishInput,
    attachments: &[AttachmentInput],
) -> PResult<String> {
    if attachments.is_empty() {
        return Ok(serde_json::to_string(input)?);
    }
    if attachments.len() > MAX_ATTACHMENTS
        || attachments
            .iter()
            .map(|item| item.content.len())
            .sum::<usize>()
            > MAX_ATTACHMENT_BYTES
    {
        return Err(fault(413, "task_attachments_limit"));
    }
    let mut digests = Vec::with_capacity(attachments.len());
    for item in attachments {
        if item.name.trim().is_empty()
            || item.name.len() > crate::limits::ATTACHMENT_NAME_BYTES
            || matches!(item.name.as_str(), "." | "..")
            || item.name.contains(['/', '\\', ':'])
            || item.name.chars().any(char::is_control)
            || item.media_type.len() > crate::limits::ATTACHMENT_MEDIA_TYPE_BYTES
            || !item.media_type.contains('/')
            || item.media_type.chars().any(|c| !c.is_ascii_graphic())
        {
            return Err(fault(400, "invalid_task_attachment"));
        }
        let digest = Sha256::digest(&item.content);
        let digest = digest
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>();
        digests.push((&item.name, &item.media_type, digest));
    }
    Ok(serde_json::to_string(&(input, digests))?)
}

pub(super) fn insert(
    tx: &Transaction<'_>,
    task: &str,
    attachments: &[AttachmentInput],
) -> PResult<()> {
    if attachments.is_empty() {
        return Ok(());
    }
    let (count, bytes): (usize, usize) = tx.query_row(
        "SELECT count(*),coalesce(sum(length(content)),0) FROM board_task_attachments WHERE task_id=?",
        [task], |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    if count + attachments.len() > MAX_ATTACHMENTS
        || bytes + attachments.iter().map(|item| item.content.len()).sum::<usize>() > MAX_ATTACHMENT_BYTES
    {
        return Err(fault(413, "task_attachments_limit"));
    }
    for (offset, item) in attachments.iter().enumerate() {
        let position = count + offset;
        tx.execute(
            "INSERT INTO board_task_attachments(task_id,position,name,media_type,content) VALUES(?,?,?,?,?)",
            params![task, position, item.name, item.media_type, item.content],
        )?;
    }
    Ok(())
}

pub(super) fn metadata(tx: &Transaction<'_>, task: &str) -> PResult<Vec<Metadata>> {
    let mut stmt = tx.prepare_cached(
        "SELECT name,media_type,length(content) FROM board_task_attachments WHERE task_id=? ORDER BY position",
    )?;
    Ok(stmt
        .query_map([task], |row| {
            Ok(Metadata {
                name: row.get(0)?,
                media_type: row.get(1)?,
                bytes: row.get(2)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?)
}

impl Store {
    pub fn board_attachment(&self, task: &str, position: u32) -> PResult<Vec<u8>> {
        self.lock()?
            .query_row(
                "SELECT content FROM board_task_attachments WHERE task_id=? AND position=?",
                params![task, position],
                |row| row.get(0),
            )
            .optional()?
            .ok_or_else(|| fault(404, "task_attachment_not_found"))
    }

    /// Read the attachments belonging to this Run's board root.
    pub fn board_attachments_for_run(&self, run: &str) -> PResult<Option<(String, Vec<AttachmentInput>)>> {
        let Some(scope) = self.board_run(run)? else {
            return Ok(None);
        };
        let root = scope["root_id"]
            .as_str()
            .ok_or_else(|| fault(500, "invalid_work"))?;
        let instance = scope["instance_id"]
            .as_str()
            .ok_or_else(|| fault(500, "invalid_work"))?;
        let items = {
            let connection = self.lock()?;
            let mut stmt = connection.prepare(
                "SELECT name,media_type,content FROM board_task_attachments WHERE task_id=? ORDER BY position",
            )?;
            stmt.query_map([root], |row| {
                Ok(AttachmentInput {
                    name: row.get(0)?,
                    media_type: row.get(1)?,
                    content: row.get(2)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?
        };
        Ok(Some((instance.to_owned(), items)))
    }
}
