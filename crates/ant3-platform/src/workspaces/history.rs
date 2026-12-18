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
            let task: String = tx.query_row(
                "SELECT coalesce(b.claimed_task_id, b.task_id, '') FROM runs r LEFT JOIN board_members b ON r.instance_id=b.instance_id
                 WHERE r.id=?", [run], |r| r.get(0))?;
            if let Some(bytes) = before {
                tx.execute("INSERT OR IGNORE INTO workspace_versions VALUES(?,?)", params![previous, bytes])?;
            }
            tx.execute("INSERT INTO workspace_changes(path,task_id,run_id,previous_digest,digest,created_at)
                VALUES(?,?,?,?,?,?)",params![path,task,run,previous,after,now()])?;
            Ok(())
        })
    }

    pub fn workspace_changes(
        &self,
        task: Option<&str>,
        path: Option<&str>,
        before: Option<i64>,
    ) -> PResult<Value> {
        self.transaction(|tx| {
            let mut stmt = tx.prepare(
                "SELECT json_object('seq',seq,'path',path,'task_id',nullif(task_id,''),'run_id',run_id,
                'previous_digest',previous_digest,'digest',digest,'created_at',created_at)
                FROM workspace_changes WHERE (?1 IS NULL OR task_id=?1) AND (?2 IS NULL OR path=?2)
                AND seq < ?3 ORDER BY seq DESC LIMIT 201",
            )?;
            let mut changes = stmt
                .query_map(params![task, path, before.unwrap_or(i64::MAX)], |r| {
                    r.get::<_, String>(0)
                })?
                .map(|v| Ok(serde_json::from_str::<Value>(&v?)?))
                .collect::<PResult<Vec<_>>>()?;
            let next = (changes.len() > 200).then(|| changes[199]["seq"].clone());
            changes.truncate(200);
            Ok(json!({"changes":changes,"next_before":next}))
        })
    }

    pub fn workspace_previous_bytes(&self, seq: i64) -> PResult<Vec<u8>> {
        let (hash, bytes): (String, Vec<u8>) = self.transaction(|tx| {
            tx.query_row(
                "SELECT v.digest,v.content FROM workspace_changes c
                JOIN workspace_versions v ON c.previous_digest=v.digest WHERE c.seq=?",
                [seq],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?
            .ok_or_else(|| fault(404, "workspace_version_not_found"))
        })?;
        if digest(&bytes) != hash {
            return Err(fault(409, "workspace_version_corrupt"));
        }
        Ok(bytes)
    }
}
