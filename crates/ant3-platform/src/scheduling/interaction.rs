use crate::identity::new_id;
use crate::{
    board::{AttachmentInput, attachments},
    language::Language,
    store::Store,
};
use ant3_plugin_api::permissions;
use ant3_storage::error::{PResult, fault};
use ant3_storage::now;
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct TaskInput {
    pub text: String,
    pub question_id: Option<String>,
    pub run_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RunControl {
    pub run_id: String,
    pub pause: bool,
}

type InputFiles = Vec<(usize, std::ops::Range<usize>)>;

impl Store {
    pub fn queue_followup(&self, task: &str, input: &TaskInput, key: &str) -> PResult<Value> {
        self.submit_task_input(task, input, key, true, &[])
    }

    pub fn request_approval(&self, run: &str, prompt: &str) -> PResult<String> {
        self.request_approval_in_mode(run, prompt, permissions::ApprovalMode::Ask)
    }

    pub fn request_approval_in_mode(
        &self,
        run: &str,
        prompt: &str,
        mode: permissions::ApprovalMode,
    ) -> PResult<String> {
        if prompt.trim().is_empty() || prompt.len() > 4096 {
            return Err(fault(400, "invalid_approval"));
        }
        let id = format!("approval:{}", new_id());
        self.database().request_approval(
            &id,
            run,
            prompt,
            &serde_json::to_string(&mode)?,
            now() + super::runs::QUESTION_TIMEOUT_MS,
            now(),
        )
    }

    pub fn approval_decision(&self, run: &str, id: &str) -> PResult<Option<bool>> {
        self.database().approval_decision(run, id, now())
    }

    pub fn close_approval(&self, run: &str, id: &str) -> PResult<()> {
        self.database().close_approval(run, id, now())
    }

    pub fn decide_approval(&self, task: &str, id: &str, allow: bool, key: &str) -> PResult<Value> {
        self.decide_scoped_approval(task, id, allow, false, key)
    }

    pub fn decide_scoped_approval(
        &self,
        task: &str,
        id: &str,
        allow: bool,
        task_scope: bool,
        key: &str,
    ) -> PResult<Value> {
        if task_scope && !allow {
            return Err(fault(400, "invalid_approval"));
        }
        crate::board::key_valid(key)?;
        self.database()
            .decide_scoped_approval(task, id, allow, task_scope, key, now())?;
        self.board_task(task)
    }

    /// Decide an approval belonging to a direct, boardless execution.
    pub fn decide_run_approval(
        &self,
        run: &str,
        id: &str,
        allow: bool,
        key: &str,
    ) -> PResult<Value> {
        crate::board::key_valid(key)?;
        self.database()
            .decide_direct_approval(run, id, allow, key, now())
    }

    pub fn control_task_run(&self, task: &str, input: &RunControl, key: &str) -> PResult<Value> {
        let run = &input.run_id;
        crate::board::key_valid(key)?;
        self.database()
            .control_task_run(task, run, input.pause, key, now())?;
        self.board_task(task)
    }

    pub fn run_should_stop(&self, run: &str) -> PResult<bool> {
        self.database().run_should_stop(run)
    }

    pub fn post_task_input(&self, task: &str, input: &TaskInput, key: &str) -> PResult<Value> {
        self.submit_task_input(task, input, key, false, &[])
    }

    pub fn submit_task_input(
        &self,
        task: &str,
        input: &TaskInput,
        key: &str,
        queued: bool,
        files: &[AttachmentInput],
    ) -> PResult<Value> {
        crate::board::key_valid(key)?;
        let text = input.text.trim();
        if ((queued || input.run_id.is_some()) && input.question_id.is_some())
            || text.is_empty()
            || text.len() > crate::core_host::limits::TASK_REPLY_BYTES
        {
            return Err(fault(400, "invalid_task_input"));
        }
        let fingerprint = if files.is_empty() {
            String::new()
        } else {
            attachments::fingerprint(&(queued, input), files)?
        };
        let input_files = files
            .iter()
            .map(
                |item| ant3_storage::repositories::interaction::InputAttachment {
                    name: &item.name,
                    media_type: &item.media_type,
                    content: &item.content,
                },
            )
            .collect::<Vec<_>>();
        let result = self.database().submit_task_input(
            &ant3_storage::repositories::interaction::TaskInputCommand {
                task,
                text,
                question_id: input.question_id.as_deref(),
                run_id: input.run_id.as_deref(),
                key,
                queued,
                fingerprint: &fingerprint,
                attachments: &input_files,
                max_attachments: attachments::MAX_ATTACHMENTS,
                max_attachment_bytes: attachments::MAX_ATTACHMENT_BYTES,
                at: now(),
            },
        )?;
        if result.task_view {
            self.board_task(task)
        } else {
            Ok(result.response)
        }
    }

    pub fn resuming_user_answer(&self, agent: &str) -> PResult<bool> {
        self.database().resuming_user_answer(agent)
    }

    pub fn enable_operator_input(&self, run: &str) -> PResult<()> {
        self.database().enable_operator_input(run)
    }

    pub fn operator_input(&self, run: &str) -> PResult<ant3::session::OperatorInput> {
        Ok(self.operator_input_with_files(run)?.0)
    }

    pub fn operator_input_with_files(
        &self,
        run: &str,
    ) -> PResult<(ant3::session::OperatorInput, InputFiles)> {
        let (cursor, rows) = self.database().operator_input_snapshot(run)?;
        let latest = rows.last().map_or(cursor, |row| row.0);
        let mut files = Vec::new();
        for (index, (_, _, _, range)) in rows.iter().enumerate() {
            if let Some(range) = range {
                let [start, end]: [usize; 2] = serde_json::from_str(range)?;
                files.push((index, start..end));
            }
        }
        let messages = rows
            .into_iter()
            .map(|(_, text, question, _)| {
                if question.is_some() {
                    format!("User answer to your question:\n{text}")
                } else {
                    format!("User update for this task:\n{text}")
                }
            })
            .collect();
        Ok((
            ant3::session::OperatorInput {
                cursor: latest,
                messages,
            },
            files,
        ))
    }

    pub fn checkpoint_operator_input(
        &self,
        run: &str,
        agent: &str,
        revision: u64,
        checkpoint: &ant3::session::SessionCheckpoint,
        cursor: i64,
        closed: bool,
    ) -> ant3::Result<bool> {
        self.database()
            .checkpoint_operator_input(
                &ant3_storage::repositories::interaction::CheckpointOperatorInput {
                    run,
                    agent,
                    revision,
                    header: &checkpoint.header,
                    events_from: checkpoint.events_from,
                    events: &checkpoint.events,
                    cursor,
                    closed,
                    at: now(),
                },
            )
            .map_err(crate::store::session_error)
    }

    pub fn task_execution_status(&self, task: &str) -> PResult<Value> {
        self.task_execution_status_in(task, Language::default())
    }

    pub fn task_execution_status_in(&self, task: &str, language: Language) -> PResult<Value> {
        let task = self.board_task(task)?;
        let root = task["root_id"].as_str().unwrap_or_default();
        let rows = self.database().execution_status_rows(root)?;
        let summary = execution_summary(&task, &rows, language);
        Ok(
            json!({"task_id":task["id"],"state":task["state"],"runs":rows,"questions":task["questions"],"can_continue":task["can_continue"],"summary":summary}),
        )
    }
}

fn execution_summary(task: &Value, runs: &[Value], language: Language) -> String {
    let task_state = match (task["state"].as_str(), task["run_control"].as_str()) {
        (_, Some("pausing")) => "任务正在打断",
        (_, Some("paused")) => "任务已暂停",
        (_, Some("resuming")) => "任务正在恢复",
        (Some("scheduled"), _) => "任务等待定时触发",
        (Some("completed"), _) => "任务已完成",
        (Some("cancelled"), _) => "任务已取消",
        (Some("failed"), _) => "任务执行失败",
        (Some("interrupted"), _) => "任务已中断，最后一步需核对",
        (Some("blocked"), _) => "任务受阻",
        (Some("waiting"), _) => "任务正在等待分工结果",
        (Some("pending"), _) => "任务等待安排",
        _ => "任务正在推进",
    };
    let mut lines = vec![language.text(task_state).to_owned()];
    for run in runs.iter().take(12) {
        let title = run["task_title"]
            .as_str()
            .unwrap_or_else(|| language.text("执行步骤"));
        let step = &run["last_event"];
        let phase = match run["state"].as_str() {
            Some("waiting") if run["operator_paused"] == 1 => language.text("已暂停").to_owned(),
            Some("waiting") if run["question"].is_object() => {
                language.text("等待用户回答").to_owned()
            }
            Some("waiting") => language.text("定时等待").to_owned(),
            Some("queued") => language.text("等待执行").to_owned(),
            Some("completed") => language.text("已完成").to_owned(),
            Some("cancelled") => language.text("已取消").to_owned(),
            Some("failed") => language.text("失败").to_owned(),
            Some("interrupted") => language.text("结果待核对").to_owned(),
            _ => match step["kind"].as_str() {
                Some("execution.tool_started" | "execution.tool_progress") => language.format(
                    "正在执行 {}",
                    step["tool"]
                        .as_str()
                        .unwrap_or_else(|| language.text("工具")),
                ),
                Some("execution.model_started" | "execution.model_progress") => {
                    language.text("等待模型响应").to_owned()
                }
                Some("execution.command_update") => {
                    let elapsed = step["elapsed_secs"].as_u64().unwrap_or_default();
                    let bytes = step["output_bytes"].as_u64().unwrap_or_default();
                    let quiet = step["quiet_secs"].as_u64().unwrap_or_default();
                    language
                        .text("命令已运行 {} 秒，输出 {} 字节，静默 {} 秒")
                        .replacen("{}", &elapsed.to_string(), 1)
                        .replacen("{}", &bytes.to_string(), 1)
                        .replacen("{}", &quiet.to_string(), 1)
                }
                _ => language.text("执行中").to_owned(),
            },
        };
        let receipts = run["receipt_count"].as_u64().unwrap_or(0);
        let mut line = format!(
            "{title} · {phase} · {}",
            language.format("{} 项工具回执", receipts)
        );
        if let Some(at) = step["at"].as_i64() {
            // Use elapsed time rather than assuming the daemon timezone matches the client.
            let elapsed = now().saturating_sub(at).max(0) / 1000;
            line.push_str(&format!(" · {}", language.format("{} 秒前更新", elapsed)));
        }
        if let Some(reason) = run["question"]["prompt"]
            .as_str()
            .or_else(|| run["wait"]["reason"].as_str())
        {
            line.push_str(&format!(" · {reason}"));
        }
        let failure = &run["last_failure"];
        if let Some(code) = failure["error"].as_str().or_else(|| run["error"].as_str()) {
            line.push_str(&format!(" · {}", language.format("最近异常 {}", code)));
        } else if let Some(exit) = failure["exit_code"].as_i64() {
            line.push_str(&format!(
                " · {}",
                language.format("最近命令退出码 {}", exit)
            ));
        }
        lines.push(line);
    }
    lines.join("\n")
}
