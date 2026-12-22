use super::*;

impl Store {
    pub fn record_workspace_change(
        &self,
        run: &str,
        path: &str,
        before: Option<&[u8]>,
        after: Option<&str>,
    ) -> PResult<()> {
        let previous = before.map(digest);
        if previous.as_deref() == after {
            return Ok(());
        }
        self.transaction(|tx| {
            let task = ant3_storage::repositories::workspace_history::run_task(tx, run)?;
            ant3_storage::repositories::workspace_history::record(
                tx, path, &task, run, previous.as_deref(), after, now(), before,
            )
        })
    }

    pub fn workspace_changes(
        &self,
        task: Option<&str>,
        path: Option<&str>,
        before: Option<i64>,
    ) -> PResult<Value> {
        self.transaction(|tx| {
            ant3_storage::repositories::workspace_history::changes(
                tx, task, path, before.unwrap_or(i64::MAX),
            )
        })
    }

    pub fn workspace_previous_bytes(&self, seq: i64) -> PResult<Vec<u8>> {
        let (hash, bytes) = self.transaction(|tx|
            ant3_storage::repositories::workspace_history::previous_bytes(tx, seq)
        )?;
        if digest(&bytes) != hash {
            return Err(fault(409, "workspace_version_corrupt"));
        }
        Ok(bytes)
    }
}
