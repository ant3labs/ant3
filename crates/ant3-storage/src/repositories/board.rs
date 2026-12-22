//! Board read models used by the scheduler.

use crate::{Database, PResult};
use rusqlite::{OptionalExtension, Transaction, params};
use serde_json::Value;

/// The base task projection belongs to Storage because it is a database read
/// model, not a scheduling decision.
pub fn task_base(tx: &Transaction<'_>, id: &str) -> PResult<Option<Value>> {
    let body: Option<String> = tx
        .query_row(
            "SELECT json_object('id',id,'root_id',root_id,'parent_id',parent_id,'title',title,'instructions',instructions,'acceptance',acceptance,'state',state,'depth',depth,'route_state',route_state,'preset_name',preset_name,'preset_version',preset_version,'route_reason',route_reason,'instance_id',instance_id,'run_id',run_id,'source_run_id',source_run_id,'review_level',(SELECT root.review_level FROM board_tasks root WHERE root.id=board_tasks.root_id),'collaboration',json(CASE WHEN collaboration=1 THEN 'true' ELSE 'false' END),'result',json(result),'error',error,'created_at',created_at,'finished_at',finished_at) FROM board_tasks WHERE id=?",
            [id],
            |row| row.get(0),
        )
        .optional()?;
    body.map(|body| serde_json::from_str(&body).map_err(Into::into))
        .transpose()
}

pub fn task_tools(tx: &Transaction<'_>, id: &str) -> PResult<Vec<String>> {
    let raw: Option<String> = tx
        .query_row(
            "SELECT tools FROM board_required_tools WHERE task_id=?",
            [id],
            |row| row.get(0),
        )
        .optional()?;
    Ok(raw
        .map(|value| serde_json::from_str(&value))
        .transpose()?
        .unwrap_or_default())
}

pub fn colony_progress(
    tx: &Transaction<'_>,
    root: &str,
    created_at: i64,
) -> PResult<(usize, usize, usize)> {
    Ok(tx.query_row(
        "SELECT (SELECT count(DISTINCT instance_id) FROM board_members WHERE root_id=?1 AND created_at>=?2),
                count(*) FILTER (WHERE state='completed'),count(*) FROM board_tasks
         WHERE root_id=?1 AND parent_id IS NOT NULL AND created_at>=?2",
        params![root, created_at],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
    )?)
}

pub fn run_control(tx: &Transaction<'_>, run: &str) -> PResult<Option<String>> {
    Ok(tx
        .query_row(
            "SELECT CASE
               WHEN p.run_id IS NOT NULL AND r.state='running' THEN 'pausing'
               WHEN p.run_id IS NOT NULL AND r.state='waiting' AND w.wake_at IS NULL THEN 'paused'
               WHEN p.run_id IS NOT NULL AND r.state='waiting' THEN 'resuming'
               WHEN r.state='running' AND c.closed=0 THEN 'running'
             END FROM runs r
             LEFT JOIN run_pauses p ON p.run_id=r.id
             LEFT JOIN run_input_cursors c ON c.run_id=r.id
             LEFT JOIN run_waits w ON w.run_id=r.id
             WHERE r.id=? AND r.cancel_requested=0",
            [run],
            |row| row.get(0),
        )
        .optional()?
        .flatten())
}

pub fn run_wait(tx: &Transaction<'_>, run: &str) -> PResult<Option<Value>> {
    let wait: Option<String> = tx
        .query_row(
            "SELECT json_extract(report,'$.wait') FROM runs WHERE id=? AND state='waiting'",
            [run],
            |row| row.get(0),
        )
        .optional()?
        .flatten();
    wait.map(|body| serde_json::from_str(&body).map_err(Into::into))
        .transpose()
}

pub fn can_continue(tx: &Transaction<'_>, root: &str) -> PResult<bool> {
    Ok(tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM runs r JOIN board_members m ON m.run_id=r.id
         JOIN run_input_cursors c ON c.run_id=r.id
         WHERE m.root_id=? AND r.state IN ('queued','running','waiting')
           AND r.cancel_requested=0 AND c.closed=0)",
        [root],
        |row| row.get(0),
    )?)
}

pub fn pending_questions(
    tx: &Transaction<'_>,
    root: &str,
    task: &str,
    at: i64,
) -> PResult<Vec<Value>> {
    let mut statement = tx.prepare(
        "SELECT json_extract(r.report,'$.question') FROM runs r JOIN board_members m ON m.run_id=r.id
         JOIN run_waits w ON w.run_id=r.id WHERE m.root_id=? AND (?=? OR m.task_id=?)
         AND r.state='waiting' AND w.wake_at IS NULL AND r.cancel_requested=0
         AND json_extract(r.report,'$.question.expires_at')>?
         AND json_extract(r.report,'$.question.id') IS NOT NULL ORDER BY r.created_at,r.rowid",
    )?;
    statement
        .query_map(params![root, task, root, task, at], |row| row.get::<_, String>(0))?
        .map(|row| Ok(serde_json::from_str(&row?)?))
        .collect()
}

pub fn progress(
    tx: &Transaction<'_>,
    task: &str,
    run: Option<&str>,
) -> PResult<Option<Value>> {
    let Some(run) = run else { return Ok(None) };
    let body: Option<String> = tx
        .query_row(
            "SELECT json_object('run_id',progress_run_id,'message',progress_message,'updated_at',progress_updated_at) FROM board_tasks WHERE id=? AND progress_run_id=?",
            params![task, run],
            |row| row.get(0),
        )
        .optional()?;
    body.map(|value| serde_json::from_str(&value).map_err(Into::into))
        .transpose()
}

pub fn reviews(tx: &Transaction<'_>, task: &str, limit: usize) -> PResult<Vec<Value>> {
    let mut statement = tx.prepare(
        "SELECT json_object('run_id',id,'decision',review_decision,'feedback',review_feedback,'author_kind',review_author_kind,'created_at',review_created_at) FROM runs WHERE review_task_id=? ORDER BY review_created_at DESC,review_order DESC LIMIT ?",
    )?;
    statement
        .query_map(params![task, limit], |row| row.get::<_, String>(0))?
        .map(|row| Ok(serde_json::from_str(&row?)?))
        .collect()
}

pub fn verification(tx: &Transaction<'_>, task: &str) -> PResult<Option<Value>> {
    let body: Option<String> = tx
        .query_row(
            "SELECT json(verification) FROM board_tasks WHERE id=?",
            [task],
            |row| row.get(0),
        )?;
    body.map(|value| serde_json::from_str(&value).map_err(Into::into))
        .transpose()
}

pub fn notes(tx: &Transaction<'_>, root: &str, limit: usize) -> PResult<Vec<Value>> {
    let mut statement = tx.prepare(
        "SELECT json_object('key',key,'revision',revision,'body',body,'status',status,'support_score',support_score) FROM board_notes WHERE root_id=? AND status='active' ORDER BY key LIMIT ?",
    )?;
    statement
        .query_map(params![root, limit], |row| row.get::<_, String>(0))?
        .map(|row| Ok(serde_json::from_str(&row?)?))
        .collect()
}

pub fn energy(
    tx: &Transaction<'_>,
    task: &str,
) -> PResult<Option<(i64, i64, i64, i64)>> {
    Ok(tx
        .query_row(
            "SELECT energy_budget,energy_reserved,energy_spent,energy_refunded FROM board_tasks WHERE id=? AND energy_budget IS NOT NULL",
            [task],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .optional()?)
}

pub fn task_ids(tx: &Transaction<'_>, root: Option<&str>) -> PResult<Vec<String>> {
    let mut statement = tx.prepare(
        "SELECT id FROM board_tasks WHERE (? IS NULL OR root_id=?) ORDER BY created_at,rowid",
    )?;
    Ok(statement
        .query_map(params![root, root], |row| row.get(0))?
        .collect::<Result<Vec<_>, _>>()?)
}

pub fn set_required_tools(tx: &Transaction<'_>, task: &str, tools: &[String]) -> PResult<()> {
    tx.execute(
        "INSERT INTO board_required_tools(task_id,tools) VALUES(?,?)",
        params![task, serde_json::to_string(tools)?],
    )?;
    Ok(())
}

pub fn update_progress(
    tx: &Transaction<'_>,
    task: &str,
    run: &str,
    message: &str,
    at: i64,
) -> PResult<bool> {
    Ok(tx.execute(
        "UPDATE board_tasks SET progress_run_id=?,progress_message=?,progress_updated_at=? WHERE id=?",
        params![run, message, at, task],
    )? > 0)
}

pub fn task_rework_state(tx: &Transaction<'_>, task: &str) -> PResult<usize> {
    Ok(tx.query_row(
        "SELECT rework_chain FROM board_tasks WHERE id=?",
        [task],
        |row| row.get(0),
    )?)
}

pub fn set_rework_state(
    tx: &Transaction<'_>,
    task: &str,
    chain: usize,
    not_before: i64,
) -> PResult<()> {
    tx.execute(
        "UPDATE board_tasks SET rework_chain=?,rework_not_before=? WHERE id=?",
        params![chain, not_before, task],
    )?;
    Ok(())
}

pub fn cooled_at(tx: &Transaction<'_>, task: &str) -> PResult<Option<i64>> {
    Ok(tx
        .query_row(
            "SELECT rework_not_before FROM board_tasks WHERE id=?",
            [task],
            |row| row.get(0),
        )
        .optional()?
        .flatten())
}

pub fn active_root_count(tx: &Transaction<'_>) -> PResult<usize> {
    Ok(tx.query_row(
        "SELECT count(*) FROM board_tasks t WHERE parent_id IS NULL AND
          (state IN ('pending','running','waiting') OR (state='completed'
            AND coalesce(json_extract(t.result,'$.completion_kind'),'review')='review' AND NOT EXISTS(
            SELECT 1 FROM runs v WHERE v.review_task_id=t.id AND v.id=t.run_id AND v.review_decision='accepted')))",
        [],
        |row| row.get(0),
    )?)
}

impl Database {
    pub fn pending_root_tasks(
        &self,
        self_select: bool,
        now: i64,
        preset_name: &str,
        preset_version: &str,
    ) -> PResult<Vec<String>> {
        let connection = self.lock()?;
        let mut statement = connection.prepare(
            "SELECT id FROM board_tasks
             WHERE parent_id IS NULL AND state='pending'
               AND (collaboration=0 OR NOT ?)
               AND route_state='unassigned' AND result IS NULL
               AND energy_budget+energy_refunded-energy_spent-energy_reserved>0
               AND (routing_retry_at IS NULL OR routing_retry_at<=?)
               AND EXISTS (SELECT 1 FROM presets
                           WHERE name=? AND version=? AND retired=0)
             ORDER BY created_at,rowid LIMIT 8",
        )?;
        Ok(statement
            .query_map(
                params![self_select, now, preset_name, preset_version],
                |row| row.get(0),
            )?
            .collect::<Result<Vec<_>, _>>()?)
    }

    pub fn preset_available(&self, name: &str, version: &str) -> PResult<bool> {
        let connection = self.lock()?;
        Ok(connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM presets WHERE name=? AND version=? AND retired=0)",
            params![name, version],
            |row| row.get(0),
        )?)
    }

    pub fn active_board_members(&self, root: &str) -> PResult<usize> {
        let connection = self.lock()?;
        Ok(connection.query_row(
            "SELECT count(*) FROM board_members a JOIN runs r ON r.id=a.run_id
             WHERE a.root_id=? AND r.state IN ('queued','running','waiting')",
            [root],
            |row| row.get(0),
        )?)
    }

    pub fn board_routing_status(&self) -> PResult<Vec<Value>> {
        let connection = self.lock()?;
        let mut statement = connection.prepare(
            "SELECT json_object('task_id',id,'attempts',routing_attempts,
                'retry_at',routing_retry_at,'state',routing_state,
                'error',routing_error,'model',json(routing_model))
             FROM board_tasks WHERE routing_order IS NOT NULL
             ORDER BY routing_order DESC LIMIT 200",
        )?;
        statement
            .query_map([], |row| row.get::<_, String>(0))?
            .map(|row| Ok(serde_json::from_str(&row?)?))
            .collect()
    }
}
