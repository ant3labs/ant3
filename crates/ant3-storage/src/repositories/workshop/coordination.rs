use super::*;

impl Database {
    pub fn save_workshop_permission_ceiling(&self, peer: &str, body: &str, at: i64) -> PResult<()> {
        self.immediate_transaction(|tx| {
            tx.execute(
                "INSERT INTO settings(key,value,updated_at) VALUES(?,?,?)
                 ON CONFLICT(key) DO UPDATE SET value=excluded.value,
                    updated_at=excluded.updated_at WHERE settings.value!=excluded.value",
                params![format!("workshop-ceiling:{peer}"), body, at],
            )?;
            Ok(())
        })
    }

    pub fn replace_workshop_experience(
        &self,
        device: &str,
        rows: &[(String, String, u32, u32, i64)],
    ) -> PResult<()> {
        self.immediate_transaction(|tx| {
            tx.execute("DELETE FROM workshop_experience WHERE device=?", [device])?;
            for (name, version, wins, losses, spent) in rows {
                tx.execute(
                    "INSERT INTO workshop_experience VALUES(?,?,?,?,?,?)",
                    params![device, name, version, wins, losses, (*spent).max(0)],
                )?;
            }
            Ok(())
        })
    }

    pub fn import_workshop_chat_message(
        &self,
        workshop: &str,
        peer: &str,
        seq: i64,
        at: i64,
        body: &str,
        reply_seq: Option<i64>,
    ) -> PResult<bool> {
        self.immediate_transaction(|tx| {
            if tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM workshop_chat WHERE workshop=? AND peer=? AND seq=?)",
                params![workshop, peer, seq],
                |row| row.get::<_, bool>(0),
            )? {
                return Ok(false);
            }
            let local_reply = reply_seq
                .map(|reply| {
                    tx.query_row(
                        "SELECT local_seq FROM workshop_chat WHERE workshop=? AND peer=? AND seq=?",
                        params![workshop, peer, reply],
                        |row| row.get::<_, i64>(0),
                    )
                    .optional()
                })
                .transpose()?
                .flatten();
            let mut message: serde_json::Value = serde_json::from_str(body)?;
            message["reply_to"] = serde_json::json!(local_reply);
            message["source_device"] = serde_json::json!(peer);
            tx.execute(
                "INSERT INTO events(kind,subject,body,at) VALUES('chat.message',?,?,?)",
                params![format!("workshop:{peer}:{seq}"), message.to_string(), at],
            )?;
            tx.execute(
                "INSERT INTO workshop_chat VALUES(?,?,?,?)",
                params![workshop, peer, seq, tx.last_insert_rowid()],
            )?;
            Ok(true)
        })
    }

    pub fn save_workshop_mirror(
        &self,
        workshop: &str,
        peer: &str,
        version: i64,
        body: &str,
    ) -> PResult<()> {
        self.immediate_transaction(|tx| {
            tx.execute(
                "INSERT INTO workshop_mirrors VALUES(?,?,?,?)
                 ON CONFLICT(workshop,peer) DO UPDATE SET version=excluded.version,
                    body=excluded.body",
                params![workshop, peer, version, body],
            )?;
            Ok(())
        })
    }

    pub fn workshop_records(&self, workshop: &str) -> PResult<Vec<(String, String)>> {
        let connection = self.lock()?;
        let mut statement = connection.prepare(
            "SELECT key,body FROM workshop_records
             WHERE workshop=? AND key NOT LIKE 'options/%'",
        )?;
        Ok(statement
            .query_map([workshop], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<Result<Vec<_>, _>>()?)
    }

    pub fn workshop_current_records(&self) -> PResult<Vec<(String, String)>> {
        let connection = self.lock()?;
        let mut statement = connection.prepare(
            "SELECT 'doc/'||id,json_object('name',name,'text',text) FROM colony_memory_documents
             UNION ALL SELECT 'pref/'||id,json_object('name',name,'text',text,'scope',scope,
                'observed',observed_at,'expires',expires_at,'corrected',corrected)
                FROM learned_memory WHERE kind='user' AND text IS NOT NULL
             UNION ALL SELECT 'project/'||lower(scope)||'/'||id,json_object('name',name,'kind',kind,
                'scope',scope,'text',text,'observed',observed_at,'expires',expires_at,'corrected',corrected)
                FROM learned_memory WHERE kind IN ('procedure','failure') AND text IS NOT NULL
                  AND scope!='*' AND instr(scope,'/')=0 AND instr(text,'/')=0
             UNION ALL SELECT key,json_quote(json_extract(value,'$.instructions'))
                FROM settings WHERE key LIKE 'preset-configuration:%'",
        )?;
        Ok(statement
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<Result<Vec<_>, _>>()?)
    }

    pub fn save_workshop_record(&self, workshop: &str, key: &str, body: &str) -> PResult<()> {
        self.immediate_transaction(|tx| {
            tx.execute(
                "INSERT INTO workshop_records VALUES(?,?,?)
                 ON CONFLICT(workshop,key) DO UPDATE SET body=excluded.body",
                params![workshop, key, body],
            )?;
            Ok(())
        })
    }

    pub fn workshop_snapshot_version(&self) -> PResult<i64> {
        let connection = self.lock()?;
        Ok(
            connection.query_row("SELECT coalesce(max(seq),0) FROM events", [], |row| {
                row.get(0)
            })?,
        )
    }

    pub fn workshop_messages_after(&self, after: i64) -> PResult<Vec<WorkshopMessage>> {
        let connection = self.lock()?;
        let mut statement = connection.prepare(
            "SELECT seq,at,body FROM events e
             WHERE seq>? AND kind='chat.message'
               AND NOT EXISTS(SELECT 1 FROM workshop_chat WHERE local_seq=e.seq)
             ORDER BY seq LIMIT 64",
        )?;
        Ok(statement
            .query_map([after], |row| {
                Ok(WorkshopMessage {
                    seq: row.get(0)?,
                    at: row.get(1)?,
                    body: row.get(2)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?)
    }

    pub fn workshop_public_presets(&self) -> PResult<Vec<String>> {
        let connection = self.lock()?;
        let mut statement = connection.prepare(
            "SELECT body FROM presets WHERE retired=0
             AND name NOT IN ('default-ant','queen-ant','soldier-ant','worker-ant')",
        )?;
        Ok(statement
            .query_map([], |row| row.get(0))?
            .collect::<Result<Vec<_>, _>>()?)
    }

    pub fn workshop_experience(&self) -> PResult<Vec<WorkshopExperience>> {
        let connection = self.lock()?;
        let mut statement = connection.prepare(
            "SELECT preset_name,preset_version,successes,failures,energy_spent
             FROM preset_experience",
        )?;
        Ok(statement
            .query_map([], |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?)
    }

    pub fn workshop_chat_cursor(&self, workshop: &str, peer: &str) -> PResult<i64> {
        let connection = self.lock()?;
        Ok(connection.query_row(
            "SELECT coalesce(max(seq),0) FROM workshop_chat WHERE workshop=? AND peer=?",
            params![workshop, peer],
            |row| row.get(0),
        )?)
    }

    pub fn workshop_activity_cursor(&self, workshop: &str, peer: &str) -> PResult<i64> {
        let connection = self.lock()?;
        Ok(connection
            .query_row(
                "SELECT seq FROM workshop_activity_cursor WHERE workshop=? AND peer=?",
                params![workshop, peer],
                |row| row.get(0),
            )
            .optional()?
            .unwrap_or(0))
    }

    pub fn running_workshop_tasks(&self) -> PResult<usize> {
        let connection = self.lock()?;
        Ok(connection.query_row(
            "SELECT count(*) FROM runs WHERE state IN ('queued','running')",
            [],
            |row| row.get(0),
        )?)
    }

    pub fn workshop_membership_body(&self) -> PResult<Option<String>> {
        let connection = self.lock()?;
        Ok(connection
            .query_row(
                "SELECT body FROM workshop_membership WHERE id=1",
                [],
                |row| row.get(0),
            )
            .optional()?)
    }

    pub fn save_workshop_membership(&self, body: &str) -> PResult<()> {
        self.immediate_transaction(|tx| {
            tx.execute(
                "INSERT INTO workshop_membership VALUES(1,?)
                 ON CONFLICT(id) DO UPDATE SET body=excluded.body",
                [body],
            )?;
            Ok(())
        })
    }

    pub fn clear_workshop_membership(&self) -> PResult<()> {
        self.immediate_transaction(|tx| {
            tx.execute(
                "DELETE FROM settings WHERE key LIKE 'workshop-ceiling:%'",
                [],
            )?;
            tx.execute("DELETE FROM workshop_membership WHERE id=1", [])?;
            Ok(())
        })
    }

    pub fn workshop_mirror(&self, workshop: &str, peer: &str) -> PResult<Option<(i64, String)>> {
        let connection = self.lock()?;
        Ok(connection
            .query_row(
                "SELECT version,body FROM workshop_mirrors WHERE workshop=? AND peer=?",
                params![workshop, peer],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?)
    }

    pub fn cleanup_workshop_ceilings(&self, peer_ids: &[String]) -> PResult<()> {
        self.immediate_transaction(|tx| {
            let keys = tx
                .prepare("SELECT key FROM settings WHERE key LIKE 'workshop-ceiling:%'")?
                .query_map([], |row| row.get::<_, String>(0))?
                .collect::<Result<Vec<_>, _>>()?;
            for key in keys {
                if !peer_ids
                    .iter()
                    .any(|peer| key == format!("workshop-ceiling:{peer}"))
                {
                    tx.execute("DELETE FROM settings WHERE key=?", [key])?;
                }
            }
            Ok(())
        })
    }
}
