//! Workspace messages and task conversations backed by the persistent event ledger.
use ant3_storage::error::{PResult, fault};
use crate::store::Store;
use serde_json::{Value, json};

use crate::language::Language;
#[path = "chat_execution.rs"]
mod execution;

fn channel_message(row: ant3_storage::repositories::chat::ChatEventRow) -> PResult<Value> {
    let mut message: Value = serde_json::from_str(&row.2)?;
    message["seq"] = row.0.into();
    message["at"] = row.1.into();
    Ok(message)
}

fn channel_message_values(seq: i64, at: i64, body: &str) -> PResult<Value> {
    channel_message((seq, at, body.to_owned()))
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
                ant3_storage::repositories::chat::message_by_key(tx, key)?
                    .map(channel_message).transpose()
            };
            if let Some(prior) = read()? {
                if prior["text"] != text || prior["reply_to"].as_i64() != reply_to {
                    return Err(fault(409, "idempotency_conflict"));
                }
                return Ok(prior);
            }
            let quote = if let Some(seq) = reply_to {
                Some(ant3_storage::repositories::chat::message_quote(tx, seq)?
                    .ok_or_else(|| fault(404, "channel_message_missing"))?)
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
        let mut messages = self.transaction(|tx|
            ant3_storage::repositories::chat::messages_before(
                tx, before.unwrap_or(i64::MAX), crate::limits::CHAT_MESSAGE_PAGE + 1,
            )
        )?.into_iter().map(channel_message).collect::<PResult<Vec<_>>>()?;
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
                let latest = ant3_storage::repositories::chat::latest_seq(tx)?;
                (0..=latest).contains(&cursor).then_some(cursor)
            } else {
                None
            };
            let rows = ant3_storage::repositories::chat::conversation_rows(
                tx, before.unwrap_or(i64::MAX), after.unwrap_or(0),
                crate::limits::CHAT_MESSAGE_PAGE + 1, after.is_some(),
            )?;
            let mut messages = Vec::new();
            let mut tasks = Vec::new();
            let mut newest = None;
            let mut oldest = None;
            let mut has_more = false;
            for (index, row) in rows.into_iter().enumerate() {
                if index == crate::limits::CHAT_MESSAGE_PAGE {
                    has_more = true;
                    break;
                }
                let seq = row.0;
                newest.get_or_insert(seq);
                oldest = Some(seq);
                if row.4 == "chat.message" {
                    messages.push(channel_message_values(
                        row.0, row.1, &row.2,
                    )?);
                } else {
                    let id = row.3;
                    tasks.push(crate::board::preview(crate::board::task(tx, &id)?));
                }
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
        self.transaction(|tx| {
        let rows = ant3_storage::repositories::chat::activity_rows(
            tx, root, after, before, milestones, crate::limits::CHAT_EVENT_PAGE + 1,
        )?;
        let mut events = rows.into_iter().map(|row| {
            let (seq,kind,subject,body,at,root,task,instance,run,preset) = (
                row.seq, row.kind, row.subject, row.body, row.at, row.root,
                row.task, row.instance, row.run, row.preset,
            );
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
                .unwrap_or(ant3_storage::repositories::chat::latest_public_seq(tx)?)
        } else {
            ant3_storage::repositories::chat::latest_public_seq(tx)?
        };
        Ok(json!({"events":events,"cursor":cursor,"has_more":has_more}))
        })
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
