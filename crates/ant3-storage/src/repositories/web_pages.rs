//! SQL projections used to recover public web evidence.

use crate::PResult;
use rusqlite::{OptionalExtension as _, Transaction, params};
use serde_json::{Value, json};

pub fn task_scope_tx(tx: &Transaction<'_>, task: &str) -> PResult<(String, i64)> {
    Ok(tx.query_row(
        "SELECT id,created_at FROM board_tasks WHERE id=?",
        [task],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?)
}

impl crate::Database {
    /// Resolve evidence only from a completed tool receipt owned by this Run.
    pub fn source_url_for_run(&self, run: &str, reference: &str) -> PResult<Option<String>> {
        let connection = self.lock()?;
        Ok(connection.query_row(
            "SELECT coalesce(json_extract(body,'$.data.output.content.source'),json_extract(body,'$.data.output.content.url'))
             FROM events WHERE subject=?1 AND kind='execution.tool_completed'
               AND json_extract(body,'$.data.call.name') IN ('web.read','browser')
               AND json_extract(body,'$.data.receipt.references.source_ref')=?2
               AND json_extract(body,'$.data.receipt.outcome')='returned'
               AND json_extract(body,'$.data.output.content.source_status')='readable'
             ORDER BY seq DESC LIMIT 1",
            params![run, reference], |row| row.get(0),
        ).optional()?)
    }

    /// Only completed search receipts from this run may supply a navigation target.
    pub fn search_result_url(&self, run: &str, reference: &str) -> PResult<Option<String>> {
        let connection = self.lock()?;
        Ok(connection.query_row(
            "SELECT json_extract(item.value,'$.url')
             FROM events e JOIN json_each(e.body,'$.data.output.content.results') item
             WHERE e.subject=?1 AND e.kind='execution.tool_completed'
               AND json_extract(e.body,'$.data.call.name')='web.search'
               AND json_extract(e.body,'$.data.receipt.outcome')='returned'
               AND item.type='object' AND json_extract(item.value,'$.link_ref')=?2
             ORDER BY e.seq DESC LIMIT 1",
            params![run, reference], |row| row.get(0),
        ).optional()?)
    }

    pub fn web_snapshot_reference(
        &self,
        run: &str,
        reference: &str,
        searching: bool,
    ) -> PResult<Option<(String, String)>> {
        let (tool, field) = if searching {
            ("web.search", "$.data.receipt.references.search_ref")
        } else {
            ("web.read", "$.data.receipt.references.source_ref")
        };
        let connection = self.lock()?;
        Ok(connection.query_row(
            "SELECT json_extract(body,'$.data.output.content.source'), json_extract(body,'$.data.output.content.digest')
             FROM events WHERE subject=?1 AND kind='execution.tool_completed'
               AND json_extract(body,'$.data.call.name')=?2 AND json_extract(body,?3)=?4
               AND json_extract(body,'$.data.receipt.outcome')='returned'
             ORDER BY seq DESC LIMIT 1", params![run, tool, field, reference],
            |row| Ok((row.get(0)?, row.get(1)?)),
        ).optional()?)
    }

    pub fn public_page_scope(&self, run: &str) -> PResult<(String, i64)> {
        self.transaction(|tx| {
            let scope = crate::repositories::board::scope(tx, run)?
                .ok_or_else(|| crate::fault(403, "board_run_not_authorized"))?;
            if scope.state != "running" || scope.cancelled {
                return Err(crate::fault(403, "board_run_not_active"));
            }
            let root_state = crate::repositories::board::task_base(tx, &scope.root)?
                .and_then(|task| task["state"].as_str().map(str::to_owned))
                .ok_or_else(|| crate::fault(404, "board_task_not_found"))?;
            if ["failed", "blocked", "cancelled", "completed"].contains(&root_state.as_str()) {
                return Err(crate::fault(403, "board_root_not_active"));
            }
            task_scope_tx(tx, &scope.root)
        })
    }
}

pub fn recovery_tx(tx: &Transaction<'_>, id: &str, cycle: i64) -> PResult<Option<Value>> {
    let run = tx
        .query_row(
            "SELECT json_extract(body,'$.previous_run_id') FROM events
             WHERE subject=? AND kind='board.task_requeued' AND seq>?
             ORDER BY seq DESC LIMIT 1",
            params![id, cycle],
            |row| row.get::<_, Option<String>>(0),
        )
        .optional()?
        .flatten()
        .or_else(|| {
            tx.query_row(
                "SELECT json_extract(body,'$.previous_run_id') FROM events
                 WHERE subject=? AND kind='task.input_received'
                   AND json_extract(body,'$.mode')='continuation'
                 ORDER BY seq DESC LIMIT 1",
                [id],
                |row| row.get::<_, Option<String>>(0),
            )
            .optional()
            .ok()
            .flatten()
            .flatten()
        });
    let Some(run) = run else { return Ok(None) };
    if !tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM runs WHERE id=? AND state='interrupted')",
        [&run],
        |row| row.get::<_, bool>(0),
    )? {
        return Ok(None);
    }
    let progress: Option<String> = tx
        .query_row(
            "SELECT substr(json_extract(body,'$.message'),1,500) FROM events
             WHERE subject=? AND kind='board.progress_updated'
               AND json_extract(body,'$.run_id')=?
               AND json_extract(body,'$.generation_seconds') IS NULL
               AND json_extract(body,'$.tool_calls') IS NULL
             ORDER BY seq DESC LIMIT 1",
            params![id, run],
            |row| row.get(0),
        )
        .optional()?;
    let mut statement = tx.prepare(
        "SELECT json_extract(body,'$.data.output.content.source'),
            json_extract(body,'$.data.output.content.digest'),
            json_extract(body,'$.data.output.content.start_byte'),
            substr(json_extract(body,'$.data.output.content.text'),1,220)
         FROM events WHERE subject=? AND kind='execution.tool_completed'
           AND json_extract(body,'$.data.call.name')='web.read'
           AND json_extract(body,'$.data.receipt.outcome')='returned'
           AND json_extract(body,'$.data.output.content.source') LIKE 'https://%'
           AND json_extract(body,'$.data.output.content.text')!=''
           AND coalesce(json_extract(body,'$.data.output.content.needs_render'),0)=0
           AND json_type(body,'$.data.output.content.digest')='text'
         ORDER BY seq DESC LIMIT 48",
    )?;
    let mut seen = std::collections::HashSet::new();
    let mut sources = Vec::new();
    let mut room = 6144;
    for row in statement.query_map([&run], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, Option<u64>>(2)?,
            row.get::<_, String>(3)?,
        ))
    })? {
        let (url, digest, offset, excerpt) = row?;
        if !seen.insert(digest.clone()) {
            continue;
        }
        let item = json!({"url":url,"byte_offset":offset,"excerpt":excerpt});
        let size = item.to_string().len();
        if size > room {
            continue;
        }
        room -= size;
        sources.push(item);
    }
    Ok(Some(
        json!({"last_milestone":progress,"public_sources":sources}),
    ))
}

impl crate::Database {
    pub fn board_recovery(&self, task: &str) -> PResult<Option<Value>> {
        self.transaction(|tx| {
            let cycle = crate::repositories::board_workshop::cycle(tx, task)?;
            recovery_tx(tx, task, cycle)
        })
    }
}
