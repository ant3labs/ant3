use ant3_storage::error::{PResult, fault};
use super::PublishInput;
use crate::store::Store;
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

pub(crate) fn fingerprint(
    input: &impl Serialize,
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
        validate_name(&item.name, &item.media_type)?;
        let digest = Sha256::digest(&item.content);
        let digest = digest
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>();
        digests.push((&item.name, &item.media_type, digest));
    }
    Ok(serde_json::to_string(&(input, digests))?)
}

pub(crate) fn insert(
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
        || bytes
            + attachments
                .iter()
                .map(|item| item.content.len())
                .sum::<usize>()
            > MAX_ATTACHMENT_BYTES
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

    pub fn board_attachment_sources(
        &self,
        run: &str,
    ) -> PResult<Option<(String, Vec<AttachmentSource>)>> {
        let Some(scope) = self.board_run(run)? else {
            return Ok(None);
        };
        let root = scope["root_id"]
            .as_str()
            .ok_or_else(|| fault(500, "invalid_work"))?;
        let instance = scope["instance_id"]
            .as_str()
            .ok_or_else(|| fault(500, "invalid_work"))?;
        let connection = self.lock()?;
        let mut stmt=connection.prepare("SELECT rowid,name,media_type,length(content) FROM board_task_attachments WHERE task_id=? ORDER BY position")?;
        let items = stmt
            .query_map([root], |r| {
                Ok(AttachmentSource {
                    store: self.clone(),
                    root: root.to_owned(),
                    rowid: r.get(0)?,
                    name: r.get(1)?,
                    media_type: r.get(2)?,
                    bytes: r.get(3)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Some((instance.to_owned(), items)))
    }

    pub fn board_attachments_for_run(
        &self,
        run: &str,
    ) -> PResult<Option<(String, Vec<AttachmentInput>)>> {
        let Some((instance, sources)) = self.board_attachment_sources(run)? else {
            return Ok(None);
        };
        let mut items = Vec::new();
        for source in sources {
            let mut content = Vec::with_capacity(source.bytes);
            source.copy_to(&mut content)?;
            items.push(AttachmentInput {
                name: source.name,
                media_type: source.media_type,
                content,
            });
        }
        Ok(Some((instance, items)))
    }
}

pub struct AttachmentSource {
    store: Store,
    root: String,
    rowid: i64,
    pub name: String,
    pub media_type: String,
    pub bytes: usize,
}

impl AttachmentSource {
    // Board attachments are append-only. Recheck the root on every read and
    // release the database lock before potentially slow filesystem writes.
    pub fn copy_to(&self, out: &mut impl std::io::Write) -> PResult<String> {
        let mut hash = Sha256::new();
        let mut buf = vec![0; self.bytes.min(1024 * 1024)];
        let mut offset = 0;
        while offset < self.bytes {
            let n = buf.len().min(self.bytes - offset);
            {
                let db = self.store.lock()?;
                let valid:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM board_task_attachments WHERE rowid=? AND task_id=? AND length(content)=?)",
                    params![self.rowid,self.root,self.bytes],|r|r.get(0))?;
                if !valid {
                    return Err(fault(409, "attachment_changed"));
                }
                let blob = db.blob_open(
                    "main",
                    "board_task_attachments",
                    "content",
                    self.rowid,
                    true,
                )?;
                blob.read_at_exact(&mut buf[..n], offset)?;
            }
            out.write_all(&buf[..n])
                .map_err(|_| fault(500, "task_attachment_workspace_error"))?;
            hash.update(&buf[..n]);
            offset += n;
        }
        Ok(hash.finalize().iter().map(|b| format!("{b:02x}")).collect())
    }
}

fn validate_name(name: &str, media_type: &str) -> PResult<()> {
    if name.trim().is_empty()
        || name.len() > crate::limits::ATTACHMENT_NAME_BYTES
        || matches!(name, "." | "..")
        || name.contains(['/', '\\', ':'])
        || name.chars().any(char::is_control)
        || media_type.len() > crate::limits::ATTACHMENT_MEDIA_TYPE_BYTES
        || !media_type.contains('/')
        || media_type.chars().any(|c| !c.is_ascii_graphic())
    {
        return Err(fault(400, "invalid_task_attachment"));
    }

    Ok(())
}

pub struct PreservedAttachment<'a> {
    pub workshop: &'a str,
    pub artifact: &'a str,
    pub digest: &'a str,
    pub name: &'a str,
    pub media_type: &'a str,
}

pub(super) enum PublicationFiles<'a> {
    Inline(&'a [AttachmentInput]),
    Preserved(PreservedAttachment<'a>),
}

impl PublicationFiles<'_> {
    pub(super) fn fingerprint(&self, input: &PublishInput) -> PResult<String> {
        match self {
            Self::Inline(items) => fingerprint(input, items),
            Self::Preserved(file) => {
                validate_name(file.name, file.media_type)?;
                let sha = file
                    .digest
                    .strip_prefix("sha256:")
                    .filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
                    .ok_or_else(|| fault(409, "invalid_artifact_digest"))?;
                // Exactly the same receipt as the previous inline handoff.
                Ok(serde_json::to_string(&(
                    input,
                    [(file.name, file.media_type, sha)],
                ))?)
            }
        }
    }

    pub(super) fn insert(&self, tx: &Transaction<'_>, task: &str) -> PResult<()> {
        let file = match self {
            Self::Inline(items) => return insert(tx, task, items),
            Self::Preserved(file) => file,
        };
        let key = params![file.workshop, file.artifact, file.digest];
        let size: usize = tx
            .query_row(
                "SELECT bytes FROM workshop_replicas WHERE workshop=? AND artifact=? AND digest=?",
                key,
                |r| r.get(0),
            )
            .optional()?
            .ok_or_else(|| fault(409, "missing_verified_replica"))?;
        if size > MAX_ATTACHMENT_BYTES {
            return Err(fault(413, "task_attachments_limit"));
        }
        tx.execute(
            "INSERT INTO board_task_attachments(task_id,position,name,media_type,content)
            VALUES(?,0,?,?,zeroblob(?))",
            params![task, file.name, file.media_type, size],
        )?;
        let mut blob = tx.blob_open(
            "main",
            "board_task_attachments",
            "content",
            tx.last_insert_rowid(),
            false,
        )?;
        let mut q=tx.prepare("SELECT offset,body FROM workshop_chunks WHERE workshop=? AND artifact=? AND digest=? ORDER BY offset")?;
        let mut rows = q.query(key)?;
        let mut total = 0;
        let mut hash = Sha256::new();
        while let Some(row) = rows.next()? {
            let offset: usize = row.get(0)?;
            let data: Vec<u8> = row.get(1)?;
            if offset != total || data.is_empty() || data.len() > size - total {
                return Err(fault(409, "workspace_artifact_integrity"));
            }
            hash.update(&data);
            blob.write_at(&data, offset)?;
            total += data.len();
        }
        if total != size
            || format!(
                "sha256:{}",
                hash.finalize()
                    .iter()
                    .map(|b| format!("{b:02x}"))
                    .collect::<String>()
            ) != file.digest
        {
            return Err(fault(409, "workspace_artifact_integrity"));
        }
        blob.close()?;
        Ok(())
    }
}
