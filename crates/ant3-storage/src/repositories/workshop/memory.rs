use super::*;

impl Database {
    pub fn delete_colony_memory_document(&self, id: &str) -> PResult<()> {
        self.immediate_transaction(|tx| {
            tx.execute("DELETE FROM colony_memory_documents WHERE id=?", [id])?;
            Ok(())
        })
    }

    pub fn colony_memory_document_fits(
        &self,
        id: &str,
        name: &str,
        additional_bytes: usize,
    ) -> PResult<bool> {
        let connection = self.lock()?;
        Ok(connection.query_row(
            "SELECT count(*)<32
                AND coalesce(sum(length(cast(text AS blob))+length(cast(name AS blob))),0)+?<=32768
                AND count(*) FILTER(WHERE name=? COLLATE NOCASE)=0
             FROM colony_memory_documents WHERE id<>?",
            params![additional_bytes, name, id],
            |row| row.get(0),
        )?)
    }

    pub fn upsert_colony_memory_document(&self, id: &str, name: &str, text: &str) -> PResult<()> {
        self.immediate_transaction(|tx| {
            tx.execute(
                "INSERT INTO colony_memory_documents(id,name,text) VALUES(?,?,?)
                 ON CONFLICT(id) DO UPDATE SET name=excluded.name,text=excluded.text,
                    revision=revision+1",
                params![id, name, text],
            )?;
            Ok(())
        })
    }

    pub fn clear_learned_memory(
        &self,
        id: &str,
        user_kind: bool,
        scope: &str,
    ) -> PResult<()> {
        self.immediate_transaction(|tx| {
            tx.execute(
                "UPDATE learned_memory SET kind=NULL,name=NULL,text=NULL,scope=NULL,evidence=NULL,
                    observed_at=NULL,expires_at=NULL,source_run=NULL,revision=revision+1
                 WHERE id=? AND ((? AND kind='user') OR
                    (NOT ? AND kind IN ('procedure','failure') AND lower(scope)=?))",
                params![id, user_kind, user_kind, scope],
            )?;
            Ok(())
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub fn upsert_learned_memory(
        &self,
        id: &str,
        kind: &str,
        scope: &str,
        name: &str,
        text: &str,
        observed: i64,
        expires: Option<i64>,
        corrected: i64,
    ) -> PResult<bool> {
        self.immediate_transaction(|tx| {
            let changed = tx.execute(
                "INSERT INTO learned_memory(id,kind,scope,name,text,observed_at,expires_at,corrected)
                 VALUES(?,?,?,?,?,?,?,?) ON CONFLICT(id) DO UPDATE SET scope=excluded.scope,
                 name=excluded.name,text=excluded.text,observed_at=excluded.observed_at,
                 expires_at=excluded.expires_at,corrected=excluded.corrected,revision=revision+1
                 WHERE kind=excluded.kind AND (kind='user' OR scope=excluded.scope)",
                params![id, kind, scope, name, text, observed, expires, corrected],
            )?;
            Ok(changed > 0)
        })
    }

    pub fn save_preset_configuration(
        &self,
        key: &str,
        instructions: &str,
        preset: &str,
        at: i64,
    ) -> PResult<bool> {
        self.immediate_transaction(|tx| {
            let changed = tx.execute(
                "INSERT INTO settings(key,value,updated_at)
                 SELECT ?1,json_object('instructions',?2,'agent_only',json('false')),?3
                 WHERE EXISTS(SELECT 1 FROM presets
                     WHERE name||'@'||version=?4 AND retired=0)
                 ON CONFLICT(key) DO UPDATE SET value=json_set(settings.value,
                     '$.instructions',?2),updated_at=?3",
                params![key, instructions, at, preset],
            )?;
            Ok(changed > 0)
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
