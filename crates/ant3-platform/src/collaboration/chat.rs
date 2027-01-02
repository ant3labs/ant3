//! Workshop conversation and task activity projections.
use crate::store::Store;
use ant3_storage::error::{PResult, fault};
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
    pub fn confirm_workshop_collaboration(&self, run: &str, text: &str) -> PResult<Value> {
        if !self.settings_config()?.collaboration {
            return Err(fault(409, "verification_requires_collaboration"));
        }
        let request = crate::core_host::board::TaskRequest {
            text: text.to_owned(),
            energy_budget: None,
            verification: None,
        };
        let attachments = self
            .board_attachments_for_run(run)?
            .map(|(_, files)| files)
            .unwrap_or_default();
        self.publish_workshop_collaboration(&request.publication(), run, &attachments)
    }

    pub fn workshop_attachment(&self, seq: i64, position: u32) -> PResult<Vec<u8>> {
        self.board_registry().workshop_attachment(seq, position)
    }

    pub fn steer_workshop_run(&self, run: &str, key: &str, text: &str) -> PResult<Value> {
        crate::board::key_valid(key)?;
        let text = text.trim();
        if text.is_empty() || text.len() > crate::limits::CHAT_MESSAGE_BYTES {
            return Err(fault(400, "invalid_channel_message"));
        }
        self.database()
            .steer_workshop_run(run, key, text, ant3_storage::now())
    }

    pub fn promote_workshop_turn_to_steer(
        &self,
        queued_run: &str,
        target_run: &str,
        key: &str,
    ) -> PResult<Value> {
        crate::board::key_valid(key)?;
        self.database().promote_workshop_turn_to_steer(
            queued_run,
            target_run,
            key,
            ant3_storage::now(),
            self.settings_config()?.energy.unknown_cost,
        )
    }

    pub fn dispatch_workshop_background_task(
        &self,
        run: &str,
        title: Option<&str>,
        instructions: &str,
        key: &str,
    ) -> PResult<Value> {
        let instructions = instructions.trim();
        if instructions.is_empty() || instructions.len() > crate::limits::CHAT_MESSAGE_BYTES {
            return Err(fault(400, "invalid_channel_message"));
        }
        let text = match title.map(str::trim).filter(|t| !t.is_empty()) {
            Some(title) => format!("{title}\n\n{instructions}"),
            None => instructions.to_owned(),
        };
        let request = crate::core_host::board::TaskRequest {
            text,
            energy_budget: None,
            verification: None,
        };
        let attachments = self
            .board_attachments_for_run(run)?
            .map(|(_, files)| files)
            .unwrap_or_default();
        self.publish_workshop_background_task(&request.publication(), run, key, &attachments)
    }

    pub fn queue_workshop_message(
        &self,
        key: &str,
        text: &str,
        attachments: &[crate::board::AttachmentInput],
    ) -> PResult<Value> {
        self.queue_workshop_message_with_schedule(key, text, attachments, None)
    }

    pub fn queue_workshop_message_with_schedule(
        &self,
        key: &str,
        text: &str,
        attachments: &[crate::board::AttachmentInput],
        schedule_task_id: Option<&str>,
    ) -> PResult<Value> {
        crate::board::key_valid(key)?;
        let text = text.trim();
        if (text.is_empty() && attachments.is_empty())
            || text.len() > crate::limits::CHAT_MESSAGE_BYTES
        {
            return Err(fault(400, "invalid_channel_message"));
        }
        let (resolved_schedule_id, prompt_input) = if let Some(raw_id) = schedule_task_id {
            let tid = self.canonical_id(crate::storage::ids::ResourceId::Task, raw_id.to_owned())?;
            let task = self.board_task(&tid)?;
            let title = task["title"].as_str().unwrap_or_default();
            let state = task["state"].as_str().unwrap_or_default();
            let instructions = task["instructions"].as_str().unwrap_or_default();
            let acceptance = task["acceptance"].as_str().unwrap_or_default();
            let paused = task["schedule_paused"].as_bool().unwrap_or(false);
            let reminder = task["reminder"].as_bool().unwrap_or(false);
            let rule = serde_json::to_string(&task["schedule_rule"]).unwrap_or_else(|_| "null".into());
            let scheduled_at = task["scheduled_at"]
                .as_i64()
                .map(|v| v.to_string())
                .unwrap_or_else(|| "null".into());
            let enriched = format!(
                "[定时任务调整上下文]\n\
                用户当前正在查看并调整以下定时任务，请直接围绕该任务响应用户要求。\n\
                - 任务 ID: {tid}\n\
                - 标题: {title}\n\
                - 状态: {state}（schedule_paused={paused}, reminder={reminder}）\n\
                - 当前规则: {rule}\n\
                - 下次执行时间戳(ms): {scheduled_at}\n\
                - 执行说明: {instructions}\n\
                - 验收标准: {acceptance}\n\n\
                操作要求：\n\
                - 若用户希望修改时间、频率、标题、提醒内容、执行说明、暂停或恢复，请直接加载并调用 `schedule.change` 工具，传入 `id: \"{tid}\"` 原地执行 `update` / `pause` / `resume`，不要重复创建新定时任务。\n\
                - 修改完成后，用简洁清晰的中文确认更新后的时间、频率与内容。\n\n\
                用户消息：\n{text}"
            );
            (Some(tid), enriched)
        } else {
            (None, text.to_owned())
        };
        let files = crate::board::attachments::run_files(attachments)?;
        let (name, version) = crate::core_host::roles::AntKind::Worker.preset();
        let fleet = self.spawn(&crate::control::fleets::Spawn {
            preset_name: name.into(),
            preset_version: version.into(),
            count: 1,
        }, "workshop-conversation-v1")?;
        let instance = fleet["instance_ids"][0].as_str()
            .ok_or_else(|| fault(500, "instance_not_found"))?;
        let key = format!("workshop-message:{key}");
        channel_message(self.database().queue_workshop_message(
            instance,
            &key,
            text,
            &prompt_input,
            &crate::identity::new_id(),
            &files,
            resolved_schedule_id.as_deref(),
        )?)
    }

    pub fn post_channel_message(
        &self,
        key: &str,
        text: &str,
        reply_to: Option<i64>,
    ) -> PResult<Value> {
        let text = text.trim();
        if key.is_empty()
            || key.len() > crate::limits::CHAT_COMMAND_KEY_BYTES
            || text.is_empty()
            || text.len() > crate::limits::CHAT_MESSAGE_BYTES
        {
            return Err(fault(400, "invalid_channel_message"));
        }
        let prior = channel_message(self.database().post_channel_message(
            key,
            text,
            reply_to,
            ant3_storage::now(),
        )?)?;
        if prior["text"] != text || prior["reply_to"].as_i64() != reply_to {
            return Err(fault(409, "idempotency_conflict"));
        }
        Ok(prior)
    }

    pub fn channel_messages(&self, before: Option<i64>) -> PResult<Value> {
        let mut messages = self
            .database()
            .chat_messages_before(
                before.unwrap_or(i64::MAX),
                crate::limits::CHAT_MESSAGE_PAGE + 1,
            )?
            .into_iter()
            .map(channel_message)
            .collect::<PResult<Vec<_>>>()?;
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
        let (rows, incremental) = self.database().chat_conversation_rows(
            before.unwrap_or(i64::MAX),
            after,
            crate::limits::CHAT_MESSAGE_PAGE + 1,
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
                messages.push(channel_message_values(row.0, row.1, &row.2)?);
            } else {
                tasks.push(crate::board::preview(self.board_task(&row.3)?));
            }
        }
        if incremental {
            std::mem::swap(&mut newest, &mut oldest);
            messages.reverse();
            tasks.reverse();
        }
        Ok(json!({
            "messages": messages, "tasks": tasks, "has_more": has_more,
            "newest_seq": newest, "oldest_seq": oldest, "incremental": incremental
        }))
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
        let rows = self.database().chat_activity_rows(
            root,
            after,
            before,
            milestones,
            crate::limits::CHAT_EVENT_PAGE + 1,
        )?;
        let mut events = rows.into_iter().map(|row| {
            let (seq,kind,subject,body,at,root,task,instance,run,preset,ant_id,ant_number) = (
                row.seq, row.kind, row.subject, row.body, row.at, row.root,
                row.task, row.instance, row.run, row.preset, row.ant_id, row.ant_number,
            );
            let body: Value = serde_json::from_str(&body)?;
            if kind=="workshop.activity" {
                let kind = body["kind"].as_str().unwrap_or_default();
                let mut data = body["data"].clone();
                let presentation = match kind {
                    "run.waiting" | "run.settled" => execution::project(kind, &data, language),
                    "execution.tool_started" | "execution.tool_progress" | "execution.tool_completed" => {
                        execution::mirrored_tool(kind, &data, language)
                    },
                    _ => None,
                };
                if let Some(presentation) = presentation {
                    data["presentation"] = serde_json::to_value(presentation)?;
                }
                return Ok(json!({"seq":seq,"kind":kind,"subject":body["task_id"],"at":at,"root_id":root,
                    "task_id":body["task_id"],"instance_id":body["instance_id"],"run_id":body["run_id"],
                    "preset_name":body["preset_name"],"ant_id":body["ant_id"],"ant_number":body["ant_number"],
                    "source_device":body["source_device"],"data":data}));
            }
            let presentation = execution::project(&kind, &body, language);
            let mut data = match kind.as_str() {
                "execution.text_delta" | "execution.text_snapshot" | "execution.text_end"
                | "execution.command_started" | "execution.command_completed"
                | "execution.plan_updated" | "execution.files_changed" => body,
                kind if kind.starts_with("execution.acp_") => acp_activity(kind, body, language),
                "execution.model_completed" => json!({"text":body["data"]["text"],"tools":body["data"]["tools"]}),
                "execution.tool_started" => {
                    let call = &body["data"]["call"];
                    json!({"id":call["id"],"name":call["name"]})
                },
                "execution.tool_progress" => json!({
                    "id": body["data"]["call"]["id"], "name": body["data"]["call"]["name"],
                    "elapsed_ms": body["data"]["elapsed_ms"], "output_bytes": body["data"]["output_bytes"],
                }),
                "execution.tool_completed" => json!({
                    "id": body["data"]["call"]["id"], "name": body["data"]["call"]["name"],
                    "outcome": body["data"]["receipt"]["outcome"],
                    "changed": body["data"]["output"]["changed"],
                    "error": body["data"]["receipt"]["error"]["code"],
                    "exit_code": body["data"]["receipt"]["exit_code"],
                    "receipt": body["data"]["receipt"],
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
            let root_id = (root != "__workshop__").then_some(root);
            Ok(json!({"seq":seq,"kind":kind,"subject":subject,"at":at,"root_id":root_id,"task_id":task,"instance_id":instance,"run_id":run,"preset_name":preset,"ant_id":ant_id,"ant_number":ant_number,"data":data}))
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
                .unwrap_or(self.database().chat_latest_public_seq()?)
        } else {
            self.database().chat_latest_public_seq()?
        };
        Ok(json!({"events":events,"cursor":cursor,"has_more":has_more,"tool_details_version":execution::TOOL_DETAILS_VERSION}))
    }
}

fn acp_activity(kind: &str, mut body: Value, language: Language) -> Value {
    let executor = body["executor"]
        .as_str()
        .unwrap_or_else(|| language.text("外部智能体"));
    let (summary, detail) = match kind {
        "execution.acp_started" => (language.format("正在运行 {}", executor), Value::Null),
        "execution.acp_update" => {
            let update = &body["update"];
            let update_kind = update["sessionUpdate"]
                .as_str()
                .unwrap_or_else(|| language.text("收到更新"));
            let label = match update_kind {
                "plan" => language.text("执行计划"),
                "tool_call" | "tool_call_update" => update["title"]
                    .as_str()
                    .unwrap_or_else(|| language.text("工具执行")),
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
            (
                format!("{executor} · {}", language.text("执行回执")),
                result,
            )
        }
        "execution.acp_error" => {
            let message = body["error"]["message"]
                .as_str()
                .unwrap_or_else(|| language.text("返回错误"));
            (format!("{executor} · {message}"), body["error"].clone())
        }
        "execution.acp_failed" => {
            let error = body["error"]
                .as_str()
                .unwrap_or_else(|| language.text("执行未完成"));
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
