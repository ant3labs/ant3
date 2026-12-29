use super::PublishInput;
use crate::store::Store;
use ant3_storage::error::{PResult, fault};
use serde::Serialize;
use sha2::{Digest, Sha256};

pub use crate::limits::TASK_ATTACHMENT_COUNT as MAX_ATTACHMENTS;
pub use crate::limits::TASK_ATTACHMENT_TOTAL_BYTES as MAX_ATTACHMENT_BYTES;
pub use ant3_storage::registry::board::AttachmentSource;

pub struct AttachmentInput {
    pub name: String,
    pub media_type: String,
    pub content: Vec<u8>,
}

pub(crate) fn fingerprint(
    input: &impl Serialize,
    attachments: &[AttachmentInput],
) -> PResult<String> {
    if attachments.is_empty() {
        return Ok(serde_json::to_string(input)?);
    }
    let digests = attachment_digests(attachments)?;
    Ok(serde_json::to_string(&(input, digests))?)
}

fn attachment_digests(attachments: &[AttachmentInput]) -> PResult<Vec<(&str, &str, String)>> {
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
        digests.push((item.name.as_str(), item.media_type.as_str(), digest));
    }
    Ok(digests)
}

pub(crate) fn run_files(
    attachments: &[AttachmentInput],
) -> PResult<ant3_storage::repositories::direct::RunFiles<'_>> {
    let digests = attachment_digests(attachments)?;
    let mut files = ant3_storage::repositories::direct::RunFiles::default();
    for ((name, media_type, digest), item) in digests.into_iter().zip(attachments) {
        files
            .records
            .push(ant3_storage::registry::board::AttachmentRecord {
                name,
                media_type,
                content: &item.content,
            });
        files.metadata.push(serde_json::json!({
            "name":name, "media_type":media_type, "bytes":item.content.len(), "sha256":digest,
        }));
    }
    Ok(files)
}

impl Store {
    pub fn board_attachment(&self, task: &str, position: u32) -> PResult<Vec<u8>> {
        self.board_registry().attachment(task, position)
    }

    pub fn board_attachment_sources(
        &self,
        run: &str,
    ) -> PResult<Option<(String, Vec<AttachmentSource>)>> {
        let Some(scope) = self.board_run(run)? else {
            return self.board_registry().direct_sources(run);
        };
        let root = scope["root_id"]
            .as_str()
            .ok_or_else(|| fault(500, "invalid_work"))?;
        let instance = scope["instance_id"]
            .as_str()
            .ok_or_else(|| fault(500, "invalid_work"))?;
        let items = self.board_registry().attachment_sources(root)?;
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
}
