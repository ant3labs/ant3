use super::*;

impl Database {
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
                && ant3_plugin_api::identity::id_suffix(id, "").is_some()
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
}
