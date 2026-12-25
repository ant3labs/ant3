use super::*;

impl Database {
    pub fn workshop_settlement_rows(&self, workshop: &str) -> PResult<Vec<WorkshopSettlementRow>> {
        let connection = self.lock()?;
        let mut statement = connection.prepare(
            "SELECT p.root,t.id,t.instance_id,t.run_id,t.state,
                    json_extract(t.result,'$.output'),t.title
             FROM workshop_participation p JOIN board_tasks t ON t.id=p.task
             WHERE p.workshop=? AND p.sent=0
               AND t.state IN ('completed','cancelled','failed','interrupted')",
        )?;
        Ok(statement
            .query_map([workshop], |row| {
                Ok(WorkshopSettlementRow {
                    root: row.get(0)?,
                    task: row.get(1)?,
                    instance: row.get(2)?,
                    run: row.get(3)?,
                    state: row.get(4)?,
                    output: row.get(5)?,
                    title: row.get(6)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?)
    }

    pub fn workshop_model_started(&self, run: &str) -> PResult<Option<String>> {
        let connection = self.lock()?;
        Ok(connection
            .query_row(
                "SELECT json_extract(body,'$.data.model') FROM events
                 WHERE kind='execution.model_started' AND subject=?
                 ORDER BY seq DESC LIMIT 1",
                [run],
                |row| row.get(0),
            )
            .optional()?
            .flatten())
    }

    pub fn workshop_lineage_agent(&self, workshop: &str, task: &str) -> PResult<Option<String>> {
        let connection = self.lock()?;
        Ok(connection
            .query_row(
                "SELECT agent FROM workshop_lineage WHERE workshop=? AND task=?",
                params![workshop, task],
                |row| row.get(0),
            )
            .optional()?)
    }

    pub fn mark_workshop_participation_sent(&self, workshop: &str, root: &str) -> PResult<()> {
        self.immediate_transaction(|tx| {
            tx.execute(
                "UPDATE workshop_participation SET sent=1 WHERE workshop=? AND root=?",
                params![workshop, root],
            )?;
            Ok(())
        })
    }

    pub fn record_workshop_settlement(
        &self,
        workshop: &str,
        root: &str,
        subject: &str,
        body: &str,
        at: i64,
    ) -> PResult<()> {
        self.immediate_transaction(|tx| {
            tx.execute(
                "INSERT INTO events(kind,subject,body,at) VALUES('chat.message',?,?,?)",
                params![subject, body, at],
            )?;
            tx.execute(
                "UPDATE workshop_participation SET sent=1 WHERE workshop=? AND root=?",
                params![workshop, root],
            )?;
            Ok(())
        })
    }

    pub fn workshop_root_participation_exists(&self, workshop: &str, task: &str) -> PResult<bool> {
        let connection = self.lock()?;
        Ok(connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM workshop_participation
             WHERE workshop=? AND task=? AND root=task)",
            params![workshop, task],
            |row| row.get(0),
        )?)
    }

    pub fn workshop_activity_rows(
        &self,
        workshop: &str,
        after: i64,
        peer: &str,
    ) -> PResult<Vec<WorkshopActivityRow>> {
        let connection = self.lock()?;
        let mut statement = connection.prepare(
            "SELECT e.seq,e.at,p.root,p.task,m.run_id,m.instance_id,i.preset_name,e.kind,e.body
             FROM workshop_participation p JOIN board_members m ON m.task_id=p.task
             JOIN board_tasks t ON t.id=p.task JOIN instances i ON i.id=m.instance_id
             JOIN events e ON e.subject IN (p.task,m.run_id)
             WHERE p.workshop=? AND p.root!=p.task AND e.seq>?
               AND EXISTS (SELECT 1 FROM json_each(p.members) WHERE value=?)
               AND (e.kind IN ('board.task_claimed','board.task_settled','board.progress_updated',
                               'execution.tool_started','execution.tool_completed','execution.model_started')
                    OR (e.kind IN ('run.waiting','run.resumed') AND json_extract(e.body,'$.reason')='model_recovery')
                    OR (e.kind='run.settled' AND json_type(e.body,'$.model_recovery_exhausted')='object'))
               AND (e.subject=m.run_id OR json_extract(e.body,'$.run_id')=m.run_id
                    OR (e.kind='board.task_settled' AND t.run_id=m.run_id))
             ORDER BY e.seq LIMIT 64",
        )?;
        Ok(statement
            .query_map(params![workshop, after, peer], |row| {
                Ok(WorkshopActivityRow {
                    seq: row.get(0)?,
                    at: row.get(1)?,
                    root: row.get(2)?,
                    task: row.get(3)?,
                    run: row.get(4)?,
                    instance: row.get(5)?,
                    preset: row.get(6)?,
                    kind: row.get(7)?,
                    body: row.get(8)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?)
    }

    pub fn import_workshop_activity(
        &self,
        workshop: &str,
        peer: &str,
        root: &str,
        seq: i64,
        at: i64,
        body: &str,
    ) -> PResult<bool> {
        self.immediate_transaction(|tx| {
            if tx.execute(
                "INSERT INTO workshop_activity_cursor(workshop,peer,seq)
                 VALUES(?,?,?) ON CONFLICT(workshop,peer) DO UPDATE SET seq=excluded.seq
                 WHERE excluded.seq>workshop_activity_cursor.seq",
                params![workshop, peer, seq],
            )? == 0
            {
                return Ok(false);
            }
            tx.execute(
                "INSERT INTO events(kind,subject,body,at)
                 SELECT 'workshop.activity',p.root,?,? FROM workshop_participation p
                 WHERE p.workshop=? AND p.root=? AND p.task=p.root
                   AND EXISTS (SELECT 1 FROM json_each(p.members) WHERE value=?)",
                params![body, at, workshop, root, peer],
            )?;
            Ok(true)
        })
    }
}
