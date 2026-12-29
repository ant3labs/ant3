//! Direct execution requests that deliberately bypass the task board.
use crate::identity::new_id;
use crate::store::Store;
use ant3_storage::error::{PResult, fault};
use serde_json::Value;

/// Queue one execution on an already provisioned local instance.
///
/// The instance profile is the selected device and Harness configuration for
/// this first migration slice. The profile remains immutable while the run is
/// active, and the existing run lease loop handles dispatch and recovery.
impl Store {
    pub fn queue_direct_run(&self, instance: &str, input: &str, key: &str, root: Option<&str>) -> PResult<Value> {
        self.queue_direct_with_files(instance, input, key, root, &[])
    }

    pub fn queue_direct_with_files(
        &self,
        instance: &str,
        input: &str,
        key: &str,
        root: Option<&str>,
        attachments: &[crate::board::AttachmentInput],
    ) -> PResult<Value> {
        crate::board::key_valid(key)?;
        let input = input.trim();
        if input.is_empty() || input.len() > crate::limits::RUN_INPUT_BYTES {
            return Err(fault(400, "invalid_direct_input"));
        }
        let files = crate::board::attachments::run_files(attachments)?;
        let request = ant3_storage::repositories::direct::DirectInput {
            text: input,
            files: &files,
        };
        self.database().queue_direct_run(
            instance,
            request,
            key,
            &new_id(),
            root.map(|id| (id, crate::limits::INSTANCES)),
        )
    }
}
