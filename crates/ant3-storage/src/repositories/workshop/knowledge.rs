use super::*;

impl Database {
    pub fn replace_workshop_knowledge(
        &self,
        workshop: &str,
        peer: &str,
        rows: &[WorkshopKnowledgeRow<'_>],
    ) -> PResult<()> {
        self.immediate_transaction(|tx| {
            tx.execute(
                "DELETE FROM workshop_knowledge WHERE workshop=? AND peer=?",
                params![workshop, peer],
            )?;
            for row in rows {
                tx.execute(
                    "INSERT OR REPLACE INTO workshop_knowledge
                     VALUES(?,?,?,?,?,?)",
                    params![workshop, peer, row.topic, row.aspect, row.body, row.seen],
                )?;
            }
            Ok(())
        })
    }

    pub fn prepare_workshop_knowledge(&self) -> PResult<()> {
        self.immediate_transaction(|tx| {
            tx.execute_batch(
                "CREATE TEMP TABLE IF NOT EXISTS workshop_knowledge(
                    workshop TEXT,peer TEXT,topic TEXT,aspect TEXT,body TEXT,seen INTEGER,
                    PRIMARY KEY(workshop,peer,topic,aspect));",
            )?;
            Ok(())
        })
    }

}
