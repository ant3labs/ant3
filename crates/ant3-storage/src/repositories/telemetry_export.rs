//! Read-only export projections for OpenTelemetry.

use crate::{Database, PResult};
use rusqlite::{OptionalExtension as _, params};

#[derive(Clone, Debug)]
pub struct TelemetryOutcome {
    pub seq: i64,
    pub root: String,
    pub created_at: i64,
    pub at: i64,
    pub instructions: String,
    pub execution_state: String,
    pub verification_state: Option<String>,
    pub review_decision: Option<String>,
    pub output: Option<String>,
    pub objectives: Option<String>,
    pub kind: String,
    pub decision: Option<String>,
}

#[derive(Clone, Debug)]
pub struct TelemetryRun {
    pub seq: i64,
    pub run: String,
    pub state: String,
    pub started_at: i64,
    pub finished_at: i64,
    pub preset: String,
    pub root: String,
    pub task: Option<String>,
    pub output: Option<String>,
    pub error: Option<String>,
    pub instructions: Option<String>,
    pub auxiliary_attempt: Option<String>,
    pub event_at: i64,
    pub queued_at: i64,
}

#[derive(Clone, Debug)]
pub struct TelemetryEvent {
    pub kind: String,
    pub at: i64,
    pub body: String,
}

impl Database {
    pub fn telemetry_conversation_id(&self, root: &str) -> PResult<String> {
        let connection = self.lock()?;
        let mut current = root.to_owned();
        let mut seen = std::collections::HashSet::new();
        let mut reference = connection.prepare(
            "SELECT json_extract(snapshot,'$.referenced_task.task_id')
             FROM board_conversation_context WHERE task_id=?",
        )?;
        while seen.insert(current.clone()) {
            let Some(previous) = reference
                .query_row([&current], |row| row.get::<_, Option<String>>(0))
                .optional()?
                .flatten()
            else {
                break;
            };
            current = previous;
        }
        Ok(current)
    }

    pub fn telemetry_next_outcome(
        &self,
        enabled_at: i64,
        before: i64,
        debug: bool,
    ) -> PResult<Option<TelemetryOutcome>> {
        let connection = self.lock()?;
        connection
            .query_row(
                "SELECT e.seq,t.id,t.created_at,e.at,substr(t.instructions,1,4097),t.state,
                        v.state,r.review_decision,substr(json_extract(r.report,'$.output'),1,4097),
                        json_extract(v.verdict,'$.objectives'),e.kind,json_extract(e.body,'$.decision')
                 FROM events e JOIN board_tasks t ON t.id=e.subject AND t.parent_id IS NULL
                 JOIN runs r ON r.id=CASE WHEN e.kind='board.task_reviewed'
                     THEN json_extract(e.body,'$.run_id') ELSE t.run_id END
                 LEFT JOIN board_verifications v
                     ON v.id=json_extract(e.body,'$.id') AND v.task_id=t.id
                 WHERE e.seq>(SELECT last_seq FROM otel_export WHERE id=?3 AND enabled=1 AND enabled_at=?1)
                   AND e.seq<?2 AND r.created_at>=?1
                   AND (e.kind='board.task_reviewed' OR t.state IN ('completed','failed','interrupted','cancelled'))
                   AND EXISTS (SELECT 1 FROM events d WHERE d.subject=r.id AND d.kind='run.settled'
                       AND d.seq<e.seq AND coalesce(json_extract(d.body,'$.debug_build'),0)=?3)
                   AND ((e.kind='board.task_reviewed' AND json_extract(e.body,'$.author_kind')='operator')
                     OR (e.kind='board.audit_settled' AND v.auto_rework=0)
                     OR (e.kind='board.task_settled' AND NOT EXISTS (
                         SELECT 1 FROM events a WHERE a.subject=t.id AND a.kind='board.audit_requested'
                         AND json_extract(a.body,'$.source_run_id')=r.id)))
                 ORDER BY e.seq LIMIT 1",
                params![enabled_at, before, debug],
                |row| {
                    Ok(TelemetryOutcome {
                        seq: row.get(0)?,
                        root: row.get(1)?,
                        created_at: row.get(2)?,
                        at: row.get(3)?,
                        instructions: row.get(4)?,
                        execution_state: row.get(5)?,
                        verification_state: row.get(6)?,
                        review_decision: row.get(7)?,
                        output: row.get(8)?,
                        objectives: row.get(9)?,
                        kind: row.get(10)?,
                        decision: row.get(11)?,
                    })
                },
            )
            .optional()
            .map_err(Into::into)
    }

    pub fn telemetry_next_run(
        &self,
        enabled_at: i64,
        debug: bool,
    ) -> PResult<Option<TelemetryRun>> {
        let connection = self.lock()?;
        connection
            .query_row(
                "SELECT e.seq,r.id,r.state,coalesce(r.started_at,r.created_at),r.finished_at,
                        i.preset_name,coalesce(m.root_id,t.root_id,r.id),
                        coalesce(m.claimed_task_id,m.task_id,v.task_id),
                        substr(json_extract(r.report,'$.output'),1,4097),
                        json_extract(r.report,'$.error.code'),substr(t.instructions,1,4097),
                        CASE WHEN e.kind='execution.model_attempt' THEN e.body END,e.at,r.created_at
                 FROM events e JOIN runs r ON e.subject=r.id JOIN instances i ON i.id=r.instance_id
                 LEFT JOIN board_members m ON m.run_id=r.id
                 LEFT JOIN board_verifications v ON v.run_id=r.id
                 LEFT JOIN board_tasks t ON t.id=coalesce(m.claimed_task_id,m.task_id,v.task_id)
                 WHERE e.seq>(SELECT last_seq FROM otel_export WHERE id=?2 AND enabled=1 AND enabled_at=?1)
                    AND ((e.kind='run.settled' AND coalesce(json_extract(e.body,'$.debug_build'),0)=?2)
                        OR (e.kind='execution.model_attempt' AND json_extract(e.body,'$.purpose')='learning'
                            AND EXISTS (SELECT 1 FROM events d WHERE d.subject=r.id AND d.kind='run.settled'
                                AND coalesce(json_extract(d.body,'$.debug_build'),0)=?2)))
                    AND r.created_at>=?1 AND r.finished_at IS NOT NULL
                 ORDER BY e.seq LIMIT 1",
                params![enabled_at, debug],
                |row| {
                    Ok(TelemetryRun {
                        seq: row.get(0)?,
                        run: row.get(1)?,
                        state: row.get(2)?,
                        started_at: row.get(3)?,
                        finished_at: row.get(4)?,
                        preset: row.get(5)?,
                        root: row.get(6)?,
                        task: row.get(7)?,
                        output: row.get(8)?,
                        error: row.get(9)?,
                        instructions: row.get(10)?,
                        auxiliary_attempt: row.get(11)?,
                        event_at: row.get(12)?,
                        queued_at: row.get(13)?,
                    })
                },
            )
            .optional()
            .map_err(Into::into)
    }

    pub fn telemetry_run_verdict(&self, run: &str) -> PResult<Option<String>> {
        let connection = self.lock()?;
        Ok(connection
            .query_row(
                "SELECT json_extract(verdict,'$.status') FROM board_verifications WHERE run_id=?",
                [run],
                |row| row.get(0),
            )
            .optional()?
            .flatten())
    }

    pub fn telemetry_run_events(&self, run: &str) -> PResult<Vec<TelemetryEvent>> {
        let connection = self.lock()?;
        let mut events = connection.prepare(
            "SELECT kind,at,body FROM events WHERE subject=? AND kind IN (
                'execution.profile','execution.started','execution.text_delta','execution.plan_updated',
                'execution.model_started','execution.model_completed','execution.model_attempt','execution.tool_started',
                'execution.tool_completed','execution.skill_loaded','run.input_applied',
                'run.transferred','run.paused','run.resumed','run.waiting','run.question',
                'run.question_expired','knowledge.recall','knowledge.write','research.demand',
                'run.approval_decided','run.approval_closed') ORDER BY seq",
        )?;
        Ok(events
            .query_map([run], |row| {
                Ok(TelemetryEvent {
                    kind: row.get(0)?,
                    at: row.get(1)?,
                    body: row.get(2)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?)
    }
}
