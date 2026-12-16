//! Workspace messages and task conversations backed by the persistent event ledger.
use crate::{domain::*, store::Store};
use rusqlite::{OptionalExtension, params};
use serde_json::{Value, json};

use crate::language::Language;
#[path = "chat_execution.rs"]
mod execution;

fn channel_message(row: &rusqlite::Row<'_>) -> rusqlite::Result<Value> {
    let mut message: Value = serde_json::from_str(&row.get::<_, String>(2)?).map_err(|e| {
        rusqlite::Error::FromSqlConversionFailure(2, rusqlite::types::Type::Text, Box::new(e))
    })?;
    message["seq"] = row.get::<_, i64>(0)?.into();
    message["at"] = row.get::<_, i64>(1)?.into();
    Ok(message)
}

impl Store {
    pub fn post_channel_message(
        &self,
        key: &str,
        text: &str,
        reply_to: Option<i64>,
    ) -> PResult<Value> {
        let text = text.trim();
        if key.is_empty() || key.len() > crate::limits::CHAT_COMMAND_KEY_BYTES || text.is_empty() || text.len() > crate::limits::CHAT_MESSAGE_BYTES {
            return Err(fault(400, "invalid_channel_message"));
        }
        self.transaction(|tx| {
            let read = || {
                tx.query_row(
                    "SELECT seq,at,body FROM events WHERE kind='chat.message' AND subject=?",
                    [key],
                    channel_message,
                )
                .optional()
            };
            if let Some(prior) = read()? {
                if prior["text"] != text || prior["reply_to"].as_i64() != reply_to {
                    return Err(fault(409, "idempotency_conflict"));
                }
                return Ok(prior);
            }
            let quote = if let Some(seq) = reply_to {
                Some(
                    tx.query_row(
                        "SELECT substr(json_extract(body,'$.text'),1,160)
                         FROM events WHERE kind='chat.message' AND seq=?",
                        [seq],
                        |row| row.get::<_, String>(0),
                    )
                    .optional()?
                    .ok_or_else(|| fault(404, "channel_message_missing"))?,
                )
            } else {
                None
            };
            crate::store::event(
                tx,
                "chat.message",
                key,
                json!({"text":text,"reply_to":reply_to,"quote":quote}),
            )?;
            read()?.ok_or_else(|| fault(500, "channel_message_missing"))
        })
    }

    pub fn channel_messages(&self, before: Option<i64>) -> PResult<Value> {
        let db = self.lock()?;
        let mut query = db.prepare(
            "SELECT seq,at,body FROM events
             WHERE kind='chat.message' AND seq<? ORDER BY seq DESC LIMIT ?",
        )?;
        let mut messages = query
            .query_map(params![before.unwrap_or(i64::MAX), crate::limits::CHAT_MESSAGE_PAGE + 1], channel_message)?
            .collect::<Result<Vec<_>, _>>()?;
        let has_more = messages.len() > crate::limits::CHAT_MESSAGE_PAGE;
        messages.truncate(crate::limits::CHAT_MESSAGE_PAGE);
        Ok(json!({"messages":messages,"has_more":has_more}))
    }

    pub fn channel_conversation(&self, before: Option<i64>) -> PResult<Value> {
        self.channel_conversation_page(before, None)
    }

    pub fn channel_conversation_page(
        &self,
        before: Option<i64>,
        after: Option<i64>,
    ) -> PResult<Value> {
        self.transaction(|tx| {
            let after = if let Some(cursor) = after {
                let latest: i64 =
                    tx.query_row("SELECT coalesce(max(seq),0) FROM events", [], |r| r.get(0))?;
                (0..=latest).contains(&cursor).then_some(cursor)
            } else {
                None
            };
            let direction = if after.is_some() { "ASC" } else { "DESC" };
            let mut query = tx.prepare(&format!(
                "SELECT e.seq,e.at,e.body,e.subject,e.kind FROM events e
                 WHERE e.seq<?1 AND e.seq>?2 AND (e.kind='chat.message' OR (
                     e.kind='board.task_published' AND EXISTS(
                         SELECT 1 FROM board_tasks t WHERE t.id=e.subject AND t.parent_id IS NULL
                     )
                 ))
                 ORDER BY e.seq {direction} LIMIT ?3"
            ))?;
            let mut rows = query.query(params![before.unwrap_or(i64::MAX), after.unwrap_or(0), crate::limits::CHAT_MESSAGE_PAGE + 1])?;
            let mut messages = Vec::new();
            let mut tasks = Vec::new();
            let mut newest = None;
            let mut oldest = None;
            let mut count = 0;
            let mut has_more = false;
            while let Some(row) = rows.next()? {
                if count == crate::limits::CHAT_MESSAGE_PAGE {
                    has_more = true;
                    break;
                }
                let seq = row.get::<_, i64>(0)?;
                newest.get_or_insert(seq);
                oldest = Some(seq);
                if row.get::<_, String>(4)? == "chat.message" {
                    messages.push(channel_message(row)?);
                } else {
                    let id = row.get::<_, String>(3)?;
                    tasks.push(crate::board::preview(crate::board::task(tx, &id)?));
                }
                count += 1;
            }
            if after.is_some() {
                std::mem::swap(&mut newest, &mut oldest);
                messages.reverse();
                tasks.reverse();
            }
            Ok(json!({
                "messages": messages, "tasks": tasks, "has_more": has_more,
                "newest_seq": newest, "oldest_seq": oldest, "incremental": after.is_some()
            }))
        })
    }

    pub fn chat_events(
        &self,
        root: Option<&str>,
        after: Option<i64>,
        before: Option<i64>,
    ) -> PResult<Value> {
        self.chat_activity(root, after, before, false)
    }

    pub fn chat_activity(
        &self,
        root: Option<&str>,
        after: Option<i64>,
        before: Option<i64>,
        milestones: bool,
    ) -> PResult<Value> {
        self.chat_activity_in(root, after, before, milestones, Language::default())
    }

    pub fn chat_activity_in(
        &self,
        root: Option<&str>,
        after: Option<i64>,
        before: Option<i64>,
        milestones: bool,
        language: Language,
    ) -> PResult<Value> {
        let db = self.lock()?;
        // Page distinct sequence numbers first. A single event can belong to
        // multiple roots, all of which must be returned on the same page.
        let direction = if after.is_some() { "ASC" } else { "DESC" };
        let sql = format!(
            "WITH run_links AS (
                SELECT run_id,root_id,task_id,instance_id FROM board_members WHERE run_id IS NOT NULL
                UNION
                SELECT m.inbox_run_id,mr.root_id,NULL,r.instance_id FROM messages m
                JOIN runs r ON r.id=m.inbox_run_id
                JOIN board_members mr ON mr.instance_id=m.sender_instance_id
            ), run_scope AS (
                SELECT run_id,root_id,max(task_id) AS task_id,instance_id
                FROM run_links GROUP BY run_id,root_id,instance_id
            ), page AS MATERIALIZED (
            SELECT e.seq FROM events e
            WHERE e.seq > coalesce(?2, 0) AND (?3 IS NULL OR e.seq < ?3)
                AND e.subject IN (
                    SELECT id FROM board_tasks WHERE ?1 IS NULL OR root_id=?1
                    UNION ALL SELECT run_id FROM run_scope WHERE ?1 IS NULL OR root_id=?1
                )
                -- Legacy counters were immediately relayed up the task tree in the
                -- same transaction. Inspect only that chain, before pagination.
                AND (e.kind != 'board.progress_updated' OR NOT EXISTS (
                    WITH RECURSIVE origin(seq,body) AS (
                        SELECT e.seq,e.body UNION ALL
                        SELECT p.seq,p.body FROM origin o JOIN events p ON p.seq=o.seq-1
                        WHERE p.kind='board.progress_updated'
                          AND p.subject=json_extract(o.body,'$.child_task_id')
                    )
                    SELECT 1 FROM origin WHERE json_extract(body,'$.generation_seconds') IS NOT NULL
                        OR json_extract(body,'$.tool_calls') IS NOT NULL
                        OR json_extract(body,'$.documents_read') IS NOT NULL
                ))
                AND e.kind IN ('workshop.activity','board.task_published','board.task_title_updated','board.task_claimed','board.task_split',
                    'board.peer_recruited','board.progress_updated','board.task_settled',
                    'board.task_reviewed','board.audit_settled','board.routing_deferred',
                    'execution.started','execution.model_started','execution.model_completed',
                    'execution.tool_started','execution.tool_progress','execution.tool_completed','execution.finished',
                    'execution.model_progress',
                    'execution.text_delta','execution.text_snapshot','execution.text_end',
                    'execution.acp_started','execution.acp_update','execution.acp_request','execution.acp_notification',
                    'execution.acp_result','execution.acp_error','execution.acp_failed',
                    'execution.command_started','execution.command_completed',
                    'execution.plan_updated','execution.files_changed','run.waiting','run.paused','run.resumed','run.settled',
                    'run.question','run.input_applied','task.input_received','board.task_scheduled','board.schedule_fired')
                AND (NOT ?4 OR e.kind IN ('workshop.activity','board.task_published','board.task_title_updated','board.task_claimed','board.task_split',
                    'board.peer_recruited','board.progress_updated','board.task_settled',
                    'board.task_reviewed','board.routing_deferred','execution.tool_started','execution.tool_progress',
                    'execution.tool_completed','execution.model_started','execution.model_progress',
                    'execution.command_started','execution.command_completed',
                    'execution.plan_updated','execution.files_changed','run.waiting','run.paused','run.resumed','run.settled',
                    'execution.acp_started','execution.acp_update','execution.acp_request','execution.acp_notification',
                    'execution.acp_result','execution.acp_error','execution.acp_failed',
                    'run.question','run.input_applied','task.input_received','board.task_scheduled','board.schedule_fired'))
            ORDER BY e.seq {direction} LIMIT ?5
            )
            SELECT DISTINCT e.seq,e.kind,e.subject,e.body,e.at,
                coalesce(t.root_id,s.root_id) AS root_id,coalesce(t.id,s.task_id) AS task_id,
                coalesce(s.instance_id,json_extract(e.body,'$.instance_id')) AS instance_id,
                r.id AS run_id,coalesce(a.preset_name,ta.preset_name) AS preset_name
            FROM page JOIN events e ON e.seq=page.seq
            LEFT JOIN board_tasks t ON t.id=e.subject
            LEFT JOIN run_scope s ON s.run_id=e.subject
            LEFT JOIN runs r ON r.id=s.run_id
            LEFT JOIN instances a ON a.id=s.instance_id
            LEFT JOIN instances ta ON ta.id=json_extract(e.body,'$.instance_id')
            WHERE coalesce(t.root_id,s.root_id) IS NOT NULL
                AND (?1 IS NULL OR coalesce(t.root_id,s.root_id)=?1)
            ORDER BY e.seq {direction},root_id"
        );
        let mut stmt = db.prepare(&sql)?;
        let mut events = stmt.query_map(params![root,after,before,milestones,crate::limits::CHAT_EVENT_PAGE + 1], |r| {
            Ok((r.get::<_,i64>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?,r.get::<_,String>(3)?,r.get::<_,i64>(4)?,r.get::<_,String>(5)?,r.get::<_,Option<String>>(6)?,r.get::<_,Option<String>>(7)?,r.get::<_,Option<String>>(8)?,r.get::<_,Option<String>>(9)?))
        })?.map(|row| {
            let (seq,kind,subject,body,at,root,task,instance,run,preset) = row?;
            let body: Value = serde_json::from_str(&body)?;
            if kind=="workshop.activity" {
                return Ok(json!({"seq":seq,"kind":body["kind"],"subject":body["task_id"],"at":at,"root_id":root,
                    "task_id":body["task_id"],"instance_id":body["instance_id"],"run_id":body["run_id"],
                    "preset_name":body["preset_name"],"source_device":body["source_device"],"data":body["data"]}));
            }
            let presentation = execution::project(&kind, &body, language);
            let mut data = match kind.as_str() {
                "execution.text_delta" | "execution.text_snapshot" | "execution.text_end"
                | "execution.command_started" | "execution.command_completed"
                | "execution.plan_updated" | "execution.files_changed" => body,
                kind if kind.starts_with("execution.acp_") => acp_activity(kind, body, language),
                "execution.model_completed" => json!({"text":body["data"]["text"],"tools":body["data"]["tools"]}),
                "execution.tool_started" => json!({"id":body["data"]["id"],"name":body["data"]["name"]}),
                "execution.tool_progress" => json!({
                    "id": body["data"]["id"], "name": body["data"]["name"],
                    "elapsed_ms": body["data"]["elapsed_ms"], "output_bytes": body["data"]["output_bytes"],
                }),
                "execution.tool_completed" => json!({
                    "id": body["data"]["call"]["id"], "name": body["data"]["call"]["name"],
                    "changed": body["data"]["output"]["changed"], "error": body["data"]["output"]["content"]["error"],
                    "exit_code": body["data"]["output"]["content"]["exit_code"],
                }),
                "execution.model_started" | "execution.model_progress" => json!({
                    "round": body["data"]["round"], "elapsed_ms": body["data"]["elapsed_ms"],
                }),
                "execution.finished" => json!({"error":body["data"]["error"]}),
                "execution.started" => json!({}),
                _ => body,
            };
            if let Some(presentation) = presentation {
                data["presentation"] = serde_json::to_value(presentation)?;
            }
            Ok(json!({"seq":seq,"kind":kind,"subject":subject,"at":at,"root_id":root,"task_id":task,"instance_id":instance,"run_id":run,"preset_name":preset,"data":data}))
        }).collect::<PResult<Vec<_>>>()?;
        // A run may contribute to several roots. Keep every projection of the
        // boundary event together so a seq-only cursor cannot skip a root.
        let mut sequences = events
            .iter()
            .filter_map(|e| e["seq"].as_i64())
            .collect::<Vec<_>>();
        sequences.dedup();
        let has_more = sequences.len() > crate::limits::CHAT_EVENT_PAGE;
        if let Some(boundary) = sequences.get(crate::limits::CHAT_EVENT_PAGE) {
            events.retain(|e| e["seq"].as_i64() != Some(*boundary));
        }
        if after.is_none() {
            events.reverse();
        }
        let cursor: i64 = if after.is_some() {
            events
                .last()
                .and_then(|e| e["seq"].as_i64())
                .unwrap_or(db.query_row(
                    "SELECT coalesce(max(seq),0) FROM events WHERE ledger_internal=0",
                    [],
                    |r| r.get(0),
                )?)
        } else {
            db.query_row(
                "SELECT coalesce(max(seq),0) FROM events WHERE ledger_internal=0",
                [],
                |r| r.get(0),
            )?
        };
        Ok(json!({"events":events,"cursor":cursor,"has_more":has_more}))
    }
}

fn acp_activity(kind: &str, mut body: Value, language: Language) -> Value {
    let executor = body["executor"].as_str().unwrap_or_else(|| language.text("外部智能体"));
    let (summary, detail) = match kind {
        "execution.acp_started" => (language.format("正在运行 {}", executor), Value::Null),
        "execution.acp_update" => {
            let update = &body["update"];
            let update_kind = update["sessionUpdate"].as_str().unwrap_or_else(|| language.text("收到更新"));
            let label = match update_kind {
                "plan" => language.text("执行计划"),
                "tool_call" | "tool_call_update" => update["title"].as_str().unwrap_or_else(|| language.text("工具执行")),
                "agent_message_chunk" => language.text("回复内容"),
                "agent_thought_chunk" => language.text("思考内容"),
                "user_message_chunk" => language.text("输入回显"),
                _ => update_kind,
            };
            let mut summary = format!("{executor} · {label}");
            if let Some(status) = update["status"].as_str() {
                let status = match status {
                    "pending" => language.text("等待执行"),
                    "in_progress" => language.text("执行中"),
                    "completed" => language.text("已完成"),
                    "failed" => language.text("失败"),
                    "cancelled" => language.text("已取消"),
                    status => status,
                };
                summary.push_str(&format!(" · {status}"));
            }
            (summary, update.clone())
        }
        "execution.acp_request" | "execution.acp_notification" => {
            let method = match body["method"].as_str() {
                Some("session/request_permission") => language.text("请求权限"),
                Some(method) => method,
                None => language.text("收到更新"),
            };
            (format!("{executor} · {method}"), body["params"].clone())
        }
        "execution.acp_result" => {
            let mut result = body["result"].clone();
            if let Some(fields) = result.as_object_mut() {
                for field in ["output", "text", "content", "message"] {
                    if fields.get(field).is_some_and(|value| value.is_string()) {
                        fields.remove(field);
                    }
                }
            }
            (format!("{executor} · {}", language.text("执行回执")), result)
        }
        "execution.acp_error" => {
            let message = body["error"]["message"].as_str().unwrap_or_else(|| language.text("返回错误"));
            (format!("{executor} · {message}"), body["error"].clone())
        }
        "execution.acp_failed" => {
            let error = body["error"].as_str().unwrap_or_else(|| language.text("执行未完成"));
            (format!("{executor} · {error}"), Value::Null)
        }
        _ => return body,
    };
    body["summary"] = json!(summary);
    if !detail.is_null() && detail.as_object().is_none_or(|fields| !fields.is_empty()) {
        body["detail_text"] = json!(serde_json::to_string_pretty(&detail).unwrap_or_default());
    }
    body
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn workspace_messages_are_retry_safe_and_page_without_losing_history() {
        let store = Store::memory().unwrap();
        let first = store.post_channel_message("first", " 讨论 ", None).unwrap();
        assert_eq!(
            first,
            store.post_channel_message("first", "讨论", None).unwrap()
        );
        assert!(store.post_channel_message("first", "other", None).is_err());
        assert!(store.post_channel_message("empty", " ", None).is_err());
        assert!(
            store
                .post_channel_message("reply", "回复", Some(-1))
                .is_err()
        );
        for n in 0..100 {
            store
                .post_channel_message(&format!("m-{n}"), "继续", None)
                .unwrap();
        }
        let latest = store.channel_messages(None).unwrap();
        assert_eq!(latest["has_more"], true);
        let rows = latest["messages"].as_array().unwrap();
        assert_eq!(rows.len(), 100);
        let older = store
            .channel_messages(rows.last().unwrap()["seq"].as_i64())
            .unwrap();
        assert_eq!(older["messages"], json!([first]));
        assert_eq!(older["has_more"], false);
        let reply = store
            .post_channel_message("reply", "回复", first["seq"].as_i64())
            .unwrap();
        assert_eq!(reply["quote"], "讨论");
        assert_eq!(reply["reply_to"], first["seq"]);
    }

    #[test]
    fn conversation_paginates_messages_and_task_pairs_with_one_cursor() {
        let store = Store::memory().unwrap();
        let task = store
            .publish_board_task(
                &crate::board::PublishInput {
                    title: "Earlier request".into(),
                    instructions: "Read the workspace".into(),
                    acceptance: "Report findings".into(),
                    verification: None,
                    energy_budget: None,
                },
                "earlier-request",
            )
            .unwrap();
        for n in 0..100 {
            store
                .post_channel_message(&format!("new-{n}"), "Later message", None)
                .unwrap();
        }

        let latest = store.channel_conversation(None).unwrap();
        assert_eq!(latest["messages"].as_array().unwrap().len(), 100);
        assert_eq!(latest["tasks"], json!([]));
        assert_eq!(latest["has_more"], true);
        let older = store
            .channel_conversation(latest["oldest_seq"].as_i64())
            .unwrap();
        assert_eq!(older["messages"], json!([]));
        assert_eq!(older["tasks"][0]["id"], task["id"]);
        assert_eq!(older["newest_seq"], older["oldest_seq"]);
        assert_eq!(older["has_more"], false);
        assert_eq!(store.channel_messages(None).unwrap()["has_more"], false);
    }

    #[test]
    fn pagination_keeps_all_roots_of_an_event_together() {
        let store = Store::memory().unwrap();
        store.lock().unwrap().execute_batch(
            "INSERT INTO presets(name,version,body,created_at) VALUES('fixture','1','{}',0);
             INSERT INTO instances(id,fleet_id,preset_name,preset_version,state,snapshot,created_at)
                VALUES('sender','fleet','fixture','1','idle','{}',0),('recipient','fleet','fixture','1','idle','{}',0);
             INSERT INTO runs(id,instance_id,state,input,created_at) VALUES('source','sender','completed','',0),('shared','recipient','running','',0);
             INSERT INTO board_tasks(id,root_id,title,instructions,acceptance,state,depth,created_at)
                VALUES('root-a','root-a','a','a','a','pending',0,0),('root-b','root-b','b','b','b','pending',0,0);
             INSERT INTO board_members(instance_id,root_id,task_id,run_id,created_at) VALUES('sender','root-a','root-a','source',0);
             INSERT INTO messages(id,sender_kind,sender_instance_id,source_run_id,recipient_id,text,correlation_id,depth,created_at,delivery_state,inbox_state,inbox_run_id,received_at)
                VALUES('handoff','agent','sender','source','recipient','work','source',0,0,'delivered','running','shared',0);
             INSERT INTO board_members(instance_id,root_id,via_message,recruited_at) VALUES('sender','root-b','handoff',0);"
        ).unwrap();
        for n in 0..215 {
            store
                .record(
                    "execution.text_delta",
                    "shared",
                    json!({"generation":"g","offset":n,"text":"x"}),
                )
                .unwrap();
        }
        let latest = store.chat_events(None, None, None).unwrap();
        assert_eq!(latest["has_more"], true);
        assert_eq!(latest["events"].as_array().unwrap().len(), 400);
        let boundary = latest["events"][0]["seq"].as_i64().unwrap();
        let older = store.chat_events(None, None, Some(boundary)).unwrap();
        assert_eq!(older["events"].as_array().unwrap().len(), 30);
        let live = store.chat_events(None, Some(0), None).unwrap();
        assert_eq!(live["events"].as_array().unwrap().len(), 400);
        let next = store
            .chat_events(None, live["cursor"].as_i64(), None)
            .unwrap();
        assert_eq!(next["events"].as_array().unwrap().len(), 30);
        for pair in latest["events"].as_array().unwrap().as_chunks::<2>().0 {
            assert_eq!(pair[0]["seq"], pair[1]["seq"]);
            assert_ne!(pair[0]["root_id"], pair[1]["root_id"]);
        }
        store.record("unrelated", "other", json!({})).unwrap();
        let empty = store.chat_events(Some("unknown"), Some(0), None).unwrap();
        assert!(empty["events"].as_array().unwrap().is_empty());
        assert!(empty["cursor"].as_i64() > latest["cursor"].as_i64());
    }
}
