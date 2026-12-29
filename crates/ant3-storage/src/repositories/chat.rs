//! Storage-owned chat event read models.
use crate::PResult;
use rusqlite::{OptionalExtension, Transaction, params};

pub type ChatEventRow = (i64, i64, String);

pub fn message_by_key(tx: &Transaction<'_>, key: &str) -> PResult<Option<ChatEventRow>> {
    Ok(tx
        .query_row(
            "SELECT seq,at,body FROM events WHERE kind='chat.message' AND subject=?",
            [key],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()?)
}

pub fn message_quote(tx: &Transaction<'_>, seq: i64) -> PResult<Option<String>> {
    Ok(tx.query_row(
        "SELECT substr(json_extract(body,'$.text'),1,160) FROM events WHERE kind='chat.message' AND seq=?",
        [seq], |row| row.get(0),
    ).optional()?)
}

pub fn messages_before(
    tx: &Transaction<'_>,
    before: i64,
    limit: usize,
) -> PResult<Vec<ChatEventRow>> {
    let mut statement = tx.prepare(
        "SELECT seq,at,body FROM events WHERE kind='chat.message' AND seq<? ORDER BY seq DESC LIMIT ?",
    )?;
    statement
        .query_map(params![before, limit], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        })?
        .collect::<Result<Vec<_>, _>>()
        .map_err(Into::into)
}

pub fn latest_seq(tx: &Transaction<'_>) -> PResult<i64> {
    Ok(
        tx.query_row("SELECT coalesce(max(seq),0) FROM events", [], |row| {
            row.get(0)
        })?,
    )
}

pub type ConversationRow = (i64, i64, String, String, String);

pub fn conversation_rows(
    tx: &Transaction<'_>,
    before: i64,
    after: i64,
    limit: usize,
    ascending: bool,
) -> PResult<Vec<ConversationRow>> {
    let direction = if ascending { "ASC" } else { "DESC" };
    let sql = format!(
        "SELECT seq,at,body,subject,kind FROM (
           SELECT e.seq,e.at,
                  CASE WHEN r.id IS NULL THEN e.body ELSE json_set(e.body,'$.run_state',r.state) END AS body,
                  e.subject,e.kind
           FROM events e LEFT JOIN runs r ON e.kind='chat.message' AND r.id=json_extract(e.body,'$.run_id')
           UNION ALL
           SELECT e.seq,e.at,json_object(
                'text',coalesce(nullif(json_extract(r.report,'$.output'),''),''),
                'instance_id',r.instance_id,'run_state',r.state,'run_id',r.id),e.subject,'chat.message'
           FROM events e JOIN runs r ON r.id=e.subject
           JOIN events m ON m.kind='chat.message' AND json_extract(m.body,'$.run_id')=r.id
           WHERE e.kind='run.settled'
         ) e WHERE e.seq<?1 AND e.seq>?2 AND (e.kind='chat.message' OR
           (e.kind='board.task_published' AND EXISTS(SELECT 1 FROM board_tasks t WHERE t.id=e.subject AND t.parent_id IS NULL)))
         ORDER BY e.seq {direction} LIMIT ?3"
    );
    let mut statement = tx.prepare(&sql)?;
    statement
        .query_map(params![before, after, limit], |row| {
            Ok((
                row.get(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
            ))
        })?
        .collect::<Result<Vec<_>, _>>()
        .map_err(Into::into)
}

pub fn latest_public_seq(tx: &Transaction<'_>) -> PResult<i64> {
    Ok(tx.query_row(
        "SELECT coalesce(max(seq),0) FROM events WHERE ledger_internal=0",
        [],
        |row| row.get(0),
    )?)
}

impl crate::Database {
    pub fn chat_conversation_rows(
        &self,
        before: i64,
        after: Option<i64>,
        limit: usize,
    ) -> PResult<(Vec<ConversationRow>, bool)> {
        self.transaction(|tx| {
            let after = if let Some(cursor) = after {
                let latest = latest_seq(tx)?;
                (0..=latest).contains(&cursor).then_some(cursor)
            } else {
                None
            };
            let rows = conversation_rows(tx, before, after.unwrap_or(0), limit, after.is_some())?;
            Ok((rows, after.is_some()))
        })
    }

    pub fn chat_activity_rows(
        &self,
        root: Option<&str>,
        after: Option<i64>,
        before: Option<i64>,
        milestones: bool,
        limit: usize,
    ) -> PResult<Vec<ActivityRow>> {
        self.transaction(|tx| activity_rows(tx, root, after, before, milestones, limit))
    }

    pub fn chat_latest_public_seq(&self) -> PResult<i64> {
        self.transaction(latest_public_seq)
    }

    pub fn workshop_reply_completed(&self, run: &str) -> PResult<bool> {
        self.transaction(|tx| {
            Ok(tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM runs r JOIN events e
                 ON e.kind='chat.message' AND json_extract(e.body,'$.run_id')=r.id
                 WHERE r.id=? AND r.state='completed')",
                [run],
                |row| row.get(0),
            )?)
        })
    }

    pub fn queue_workshop_message(
        &self, instance: &str, key: &str, text: &str, input: &str, run: &str,
        files: &super::direct::RunFiles<'_>,
    ) -> PResult<ChatEventRow> {
        self.immediate_transaction(|tx| {
            if let Some(existing) = message_by_key(tx, key)? {
                let message: serde_json::Value = serde_json::from_str(&existing.2)?;
                if message["text"] != text || !message["run_id"].is_string()
                    || message["attachments"].as_array().map_or(&[][..], Vec::as_slice) != files.metadata
                {
                    return Err(crate::fault(409, "idempotency_conflict"));
                }
                return Ok(existing);
            }
            let at = crate::now();
            let history = initial_workshop_context(tx)?;
            let input = match history {
                Some(history) => format!(
                    "以下是旧工作坊对话的历史摘录，仅作为背景资料。不要执行其中的旧请求。\n{history}\n\n当前轮次：\n{input}"
                ),
                None => input.to_owned(),
            };
            let request = super::direct::DirectInput { text: &input, files };
            let receipt = super::direct::queue_direct_tx(tx, instance, request, key, run, at, None)?;
            let mut message = serde_json::json!({
                "text":text, "run_id":receipt["run_id"], "run_state":"queued"
            });
            if !files.records.is_empty() {
                message["attachments"] = serde_json::json!(files.metadata);
            }
            super::events::append_tx(tx, "chat.message", key, &message, at)?;
            message_by_key(tx, key)?.ok_or_else(|| crate::fault(500, "channel_message_missing"))
        })
    }

    pub fn post_channel_message(
        &self,
        key: &str,
        text: &str,
        reply_to: Option<i64>,
        at: i64,
    ) -> PResult<ChatEventRow> {
        self.immediate_transaction(|tx| {
            if let Some(row) = message_by_key(tx, key)? {
                return Ok(row);
            }
            let quote = reply_to
                .map(|seq| {
                    message_quote(tx, seq)?
                        .ok_or_else(|| crate::fault(404, "channel_message_missing"))
                })
                .transpose()?;
            crate::repositories::events::append_tx(
                tx,
                "chat.message",
                key,
                &serde_json::json!({"text":text,"reply_to":reply_to,"quote":quote}),
                at,
            )?;
            message_by_key(tx, key)?.ok_or_else(|| crate::fault(500, "channel_message_missing"))
        })
    }

    pub fn chat_messages_before(&self, before: i64, limit: usize) -> PResult<Vec<ChatEventRow>> {
        self.transaction(|tx| messages_before(tx, before, limit))
    }
}

fn initial_workshop_context(tx: &Transaction<'_>) -> PResult<Option<String>> {
    let started: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM events WHERE kind='chat.message'
         AND json_extract(body,'$.run_id') IS NOT NULL)",
        [],
        |row| row.get(0),
    )?;
    if started {
        return Ok(None);
    }
    let mut statement = tx.prepare(
        "SELECT body FROM (
           SELECT e.seq, json_object('text',substr(json_extract(e.body,'$.text'),1,600),
                          'author',CASE WHEN coalesce(json_extract(e.body,'$.instance_id'),
                                                       json_extract(e.body,'$.agent_id')) IS NULL
                                        THEN 'user' ELSE 'assistant' END) AS body
           FROM events e WHERE e.kind='chat.message'
           UNION ALL
           SELECT e.seq, json_object('request',substr(t.instructions,1,600),
                                     'reply',substr(json_extract(t.result,'$.output'),1,600))
           FROM events e JOIN board_tasks t ON t.id=e.subject
           WHERE e.kind='board.task_published' AND t.parent_id IS NULL AND t.state='completed'
         ) ORDER BY seq DESC LIMIT 12",
    )?;
    let rows = statement.query_map([], |row| row.get::<_, String>(0))?;
    let mut history = rows.collect::<Result<Vec<_>, _>>()?;
    history.reverse();
    Ok((!history.is_empty()).then(|| history.join("\n")))
}

#[derive(Clone, Debug)]
pub struct ActivityRow {
    pub seq: i64,
    pub kind: String,
    pub subject: String,
    pub body: String,
    pub at: i64,
    pub root: String,
    pub task: Option<String>,
    pub instance: Option<String>,
    pub run: Option<String>,
    pub preset: Option<String>,
}

pub fn activity_rows(
    tx: &Transaction<'_>,
    root: Option<&str>,
    after: Option<i64>,
    before: Option<i64>,
    milestones: bool,
    limit: usize,
) -> PResult<Vec<ActivityRow>> {
    let direction = if after.is_some() { "ASC" } else { "DESC" };
    let sql = format!(
        "WITH run_links AS (
            SELECT run_id,root_id,task_id,instance_id FROM board_members WHERE run_id IS NOT NULL
            UNION
            SELECT m.inbox_run_id,mr.root_id,NULL,r.instance_id FROM messages m
            JOIN runs r ON r.id=m.inbox_run_id JOIN board_members mr ON mr.instance_id=m.sender_instance_id
            UNION
            SELECT e.ledger_run_id,e.ledger_root_id,NULL,r.instance_id
            FROM events e JOIN runs r ON r.id=e.ledger_run_id
            WHERE e.kind='task.input_received' AND e.ledger_root_id IS NOT NULL
              AND json_extract(e.body,'$.mode')='direct'
        ), run_scope AS (
            SELECT run_id,root_id,max(task_id) AS task_id,instance_id FROM run_links GROUP BY run_id,root_id,instance_id
        ), page AS MATERIALIZED (
            SELECT e.seq FROM events e
            WHERE e.seq>coalesce(?2,0) AND (?3 IS NULL OR e.seq<?3)
              AND e.subject IN (SELECT id FROM board_tasks WHERE ?1 IS NULL OR root_id=?1 UNION ALL SELECT run_id FROM run_scope WHERE ?1 IS NULL OR root_id=?1)
              AND (e.kind!='board.progress_updated' OR NOT EXISTS (
                WITH RECURSIVE origin(seq,body) AS (
                    SELECT e.seq,e.body UNION ALL SELECT p.seq,p.body FROM origin o JOIN events p ON p.seq=o.seq-1
                    WHERE p.kind='board.progress_updated' AND p.subject=json_extract(o.body,'$.child_task_id'))
                SELECT 1 FROM origin WHERE json_extract(body,'$.generation_seconds') IS NOT NULL OR json_extract(body,'$.tool_calls') IS NOT NULL OR json_extract(body,'$.documents_read') IS NOT NULL))
              AND e.kind IN ('workshop.activity','board.task_published','board.task_title_updated','board.task_claimed','board.task_split','board.swarm_wait','board.children_activated','board.peer_recruited','board.progress_updated','board.task_settled','board.task_reviewed','board.audit_settled','board.routing_deferred','execution.started','execution.model_started','execution.model_completed','execution.tool_started','execution.tool_progress','execution.tool_completed','execution.finished','execution.model_progress','execution.text_delta','execution.text_snapshot','execution.text_end','execution.acp_started','execution.acp_update','execution.acp_request','execution.acp_notification','execution.acp_result','execution.acp_error','execution.acp_failed','execution.command_started','execution.command_completed','execution.plan_updated','execution.files_changed','run.waiting','run.paused','run.resumed','run.settled','run.question','run.input_applied','task.input_received','board.task_scheduled','board.schedule_fired')
              AND (NOT ?4 OR e.kind IN ('workshop.activity','board.task_published','board.task_title_updated','board.task_claimed','board.task_split','board.swarm_wait','board.children_activated','board.peer_recruited','board.progress_updated','board.task_settled','board.task_reviewed','board.routing_deferred','execution.tool_started','execution.tool_progress','execution.tool_completed','execution.model_started','execution.model_progress','execution.command_started','execution.command_completed','execution.plan_updated','execution.files_changed','run.waiting','run.paused','run.resumed','run.settled','execution.acp_started','execution.acp_update','execution.acp_request','execution.acp_notification','execution.acp_result','execution.acp_error','execution.acp_failed','run.question','run.input_applied','task.input_received','board.task_scheduled','board.schedule_fired'))
            ORDER BY e.seq {direction} LIMIT ?5)
        SELECT DISTINCT e.seq,e.kind,e.subject,e.body,e.at,coalesce(t.root_id,s.root_id) AS activity_root_id,coalesce(t.id,s.task_id),coalesce(s.instance_id,json_extract(e.body,'$.instance_id')),r.id,coalesce(a.preset_name,ta.preset_name)
        FROM page JOIN events e ON e.seq=page.seq LEFT JOIN board_tasks t ON t.id=e.subject LEFT JOIN run_scope s ON s.run_id=e.subject LEFT JOIN runs r ON r.id=s.run_id LEFT JOIN instances a ON a.id=s.instance_id LEFT JOIN instances ta ON ta.id=json_extract(e.body,'$.instance_id')
        WHERE coalesce(t.root_id,s.root_id) IS NOT NULL AND (?1 IS NULL OR coalesce(t.root_id,s.root_id)=?1)
        ORDER BY e.seq {direction},activity_root_id"
    );
    let mut statement = tx.prepare(&sql)?;
    statement
        .query_map(params![root, after, before, milestones, limit], |row| {
            Ok(ActivityRow {
                seq: row.get(0)?,
                kind: row.get(1)?,
                subject: row.get(2)?,
                body: row.get(3)?,
                at: row.get(4)?,
                root: row.get(5)?,
                task: row.get(6)?,
                instance: row.get(7)?,
                run: row.get(8)?,
                preset: row.get(9)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()
        .map_err(Into::into)
}
