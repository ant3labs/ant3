use super::*;

impl Database {
    pub fn workshop_offers(&self, workshop: &str, now: i64) -> PResult<Vec<WorkshopOfferRecord>> {
        let connection = self.lock()?;
        let mut statement = connection.prepare(
            "SELECT p.root,p.members,p.input,p.expires
             FROM workshop_participation p
             JOIN board_tasks t ON p.task=t.id
             WHERE p.workshop=? AND p.root=p.task AND p.expires>?
               AND t.state NOT IN ('cancelled','failed','interrupted')",
        )?;
        Ok(statement
            .query_map(params![workshop, now], |row| {
                Ok(WorkshopOfferRecord {
                    root: row.get(0)?,
                    members: row.get(1)?,
                    input: row.get(2)?,
                    expires: row.get(3)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?)
    }

    pub fn workshop_participation_exists(&self, workshop: &str, root: &str) -> PResult<bool> {
        let connection = self.lock()?;
        Ok(connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM workshop_participation WHERE workshop=? AND root=?)",
            params![workshop, root],
            |row| row.get(0),
        )?)
    }

    pub fn workshop_participation_records(
        &self,
        workshop: &str,
    ) -> PResult<Vec<WorkshopParticipationRecord>> {
        let connection = self.lock()?;
        let mut statement = connection.prepare(
            "SELECT task,root,members,expires FROM workshop_participation WHERE workshop=?",
        )?;
        Ok(statement
            .query_map([workshop], |row| {
                Ok(WorkshopParticipationRecord {
                    task: row.get(0)?,
                    root: row.get(1)?,
                    members: row.get(2)?,
                    expires: row.get(3)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?)
    }

    pub fn workshop_checkpoint(
        &self,
        workshop: &str,
        key: &str,
        run: &str,
    ) -> PResult<Option<WorkshopCheckpointRecord>> {
        let connection = self.lock()?;
        Ok(connection
            .query_row(
                "SELECT fingerprint,body FROM workshop_successors
                 WHERE workshop=? AND (key=? OR run=?)",
                params![workshop, key, run],
                |row| {
                    Ok(WorkshopCheckpointRecord {
                        fingerprint: row.get(0)?,
                        body: row.get(1)?,
                    })
                },
            )
            .optional()?)
    }

    pub fn terminal_workshop_run(
        &self,
        workshop: &str,
        task: &str,
        run: &str,
    ) -> PResult<Option<WorkshopTerminalRun>> {
        let connection = self.lock()?;
        Ok(connection
            .query_row(
                "SELECT coalesce(l.agent,a.agent_id,t.instance_id),
                        json_object('title',t.title,'state',t.state,
                          'output',json_extract(t.result,'$.output'),
                          'progress',t.progress_message)
                 FROM board_tasks t
                 JOIN runs r ON t.run_id=r.id
                 LEFT JOIN swarm_incarnations a ON a.instance_id=t.instance_id
                 LEFT JOIN workshop_lineage l ON l.task=t.id AND l.workshop=?
                 WHERE t.id=? AND t.run_id=?
                   AND t.state IN ('completed','failed','interrupted')
                   AND r.state IN ('completed','failed','interrupted')",
                params![workshop, task, run],
                |row| {
                    Ok(WorkshopTerminalRun {
                        agent: row.get(0)?,
                        report: row.get(1)?,
                    })
                },
            )
            .optional()?)
    }

    pub fn insert_workshop_checkpoint(
        &self,
        checkpoint: &WorkshopCheckpointInsert<'_>,
    ) -> PResult<()> {
        self.immediate_transaction(|tx| {
            tx.execute(
                "INSERT INTO workshop_successors(workshop,key,run,fingerprint,target,expires,body)
                 VALUES(?,?,?,?,?,?,?)",
                params![
                    checkpoint.workshop,
                    checkpoint.key,
                    checkpoint.run,
                    checkpoint.fingerprint,
                    checkpoint.target,
                    checkpoint.expires,
                    checkpoint.body
                ],
            )?;
            Ok(())
        })
    }

    pub fn pending_workshop_checkpoints(
        &self,
        workshop: &str,
        target: &str,
        now: i64,
    ) -> PResult<Vec<String>> {
        let connection = self.lock()?;
        let mut statement = connection.prepare(
            "SELECT body FROM workshop_successors WHERE workshop=? AND target=? AND expires>?",
        )?;
        Ok(statement
            .query_map(params![workshop, target, now], |row| row.get(0))?
            .collect::<Result<Vec<_>, _>>()?)
    }

    pub fn workshop_lineage_exists(&self, workshop: &str, previous_run: &str) -> PResult<bool> {
        let connection = self.lock()?;
        Ok(connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM workshop_lineage WHERE workshop=? AND previous_run=?)",
            params![workshop, previous_run],
            |row| row.get(0),
        )?)
    }

    pub fn workshop_lineage(&self, workshop: &str) -> PResult<Vec<WorkshopLineageRecord>> {
        let connection = self.lock()?;
        let mut statement = connection
            .prepare("SELECT task,agent,previous_run FROM workshop_lineage WHERE workshop=?")?;
        Ok(statement
            .query_map([workshop], |row| {
                Ok(WorkshopLineageRecord {
                    task: row.get(0)?,
                    agent: row.get(1)?,
                    previous_run: row.get(2)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?)
    }

    pub fn incarnated_agents(&self) -> PResult<Vec<(String, String)>> {
        let connection = self.lock()?;
        let mut statement = connection
            .prepare("SELECT instance_id,agent_id FROM swarm_incarnations WHERE epoch>1")?;
        Ok(statement
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<Result<Vec<_>, _>>()?)
    }

    pub fn workshop_placements(&self) -> PResult<Vec<WorkshopPlacement>> {
        let connection = self.lock()?;
        let mut statement = connection.prepare(
            "SELECT m.run_id,l.worker_id,l.generation,d.run_id IS NOT NULL
             FROM board_members m
             JOIN run_leases l ON l.run_id=m.run_id
             LEFT JOIN remote_run_dispatches d
               ON d.run_id=l.run_id AND d.generation=l.generation
             WHERE l.dispatched=1",
        )?;
        Ok(statement
            .query_map([], |row| {
                Ok(WorkshopPlacement {
                    run_id: row.get(0)?,
                    worker_id: row.get(1)?,
                    generation: row.get(2)?,
                    remote: row.get(3)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?)
    }
}

pub fn insert_lineage(
    tx: &rusqlite::Transaction<'_>,
    workshop: &str,
    task: &str,
    agent: &str,
    previous_run: &str,
) -> PResult<()> {
    tx.execute(
        "INSERT INTO workshop_lineage(workshop,task,agent,previous_run) VALUES(?,?,?,?)",
        rusqlite::params![workshop, task, agent, previous_run],
    )?;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub fn insert_participation(
    tx: &rusqlite::Transaction<'_>,
    workshop: &str,
    root: &str,
    task: &str,
    device: &str,
    members: &str,
    input: &str,
    expires: i64,
) -> PResult<()> {
    tx.execute("INSERT INTO workshop_participation(workshop,root,task,device,members,input,expires) VALUES(?,?,?,?,?,?,?)", rusqlite::params![workshop,root,task,device,members,input,expires])?;
    Ok(())
}
