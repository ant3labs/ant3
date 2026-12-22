use ant3_server::contracts::board::{task_id_suffix, task_reference};
use serde_json::Value;
use std::fmt::Write as _;

use crate::output::{clean, scalar};

#[derive(Clone, Copy)]
pub struct Language(bool);

impl Language {
    pub fn terminal() -> Self {
        let locale = ["LC_ALL", "LC_MESSAGES", "LANG"]
            .into_iter()
            .find_map(|key| std::env::var(key).ok().filter(|value| !value.is_empty()));
        Self(locale.is_some_and(|value| value.starts_with("zh")))
    }

    pub fn is_chinese(self) -> bool {
        self.0
    }

    pub fn text(self, english: &'static str, chinese: &'static str) -> &'static str {
        if self.0 { chinese } else { english }
    }

    pub fn state(self, task: &Value) -> &'static str {
        match (
            task["state"].as_str(),
            task["run_control"].as_str(),
            task["review_state"].as_str(),
        ) {
            (Some("running"), Some("pausing"), _) => self.text("Pausing", "正在暂停"),
            (Some("running" | "waiting"), Some("paused"), _) => self.text("Paused", "已暂停"),
            (Some("running" | "waiting"), Some("resuming"), _) => self.text("Resuming", "正在恢复"),
            (Some("running" | "waiting"), _, _) if items(&task["questions"]).next().is_some() => {
                self.text("Waiting for your answer", "等你回答")
            }
            (Some("scheduled"), _, _) => self.text("Scheduled", "等待定时开始"),
            (Some("staged"), _, _) => self.text("Waiting for parent step", "等待上一步完成"),
            (Some("pending"), _, Some("changes_requested")) => {
                self.text("Changes requested", "等待返工")
            }
            (Some("pending"), _, _) if task["route_state"] == "provisioned" => {
                self.text("Assigned, waiting to start", "已分配，等待开始")
            }
            (Some("pending"), _, _) => self.text("Waiting for assignment", "等待分配"),
            (Some("running"), _, _) => self.text("In progress", "执行中"),
            (Some("waiting"), _, _) => self.text("Waiting for subtasks", "等待子任务"),
            (Some("completed"), _, Some("pending")) => self.text("Ready for review", "待验收"),
            (Some("completed"), _, Some("accepted")) => self.text("Accepted", "已验收"),
            (Some("completed"), _, _) => self.text("Completed", "已完成"),
            (Some("cancelled"), _, _) => self.text("Cancelled", "已取消"),
            (Some("failed"), _, _) => self.text("Failed", "执行失败"),
            (Some("blocked"), _, _) => self.text("Blocked", "受阻"),
            (Some("interrupted"), _, _) => self.text("Interrupted", "已中断"),
            _ => self.text("Status unavailable", "暂无状态"),
        }
    }
}

pub fn id(value: &str) -> &str {
    task_id_suffix(value).unwrap_or(value)
}

const NATIVE_ACCEPTANCE: &str = "完成用户给出的目标和约束，提供可核对的结果。需要交付文件时，将文件通过 platform.workspace.publish 发布，并在回复中注明交付内容。";

pub fn task(value: &Value, acknowledgement: Option<&str>) -> String {
    let lang = Language::terminal();
    let task_id = value["id"].as_str().map(id).unwrap_or_default();
    let title = text(value, "title").unwrap_or(lang.text("Task", "任务"));
    let mut out = format!("{}\n{} · {task_id}\n", clean(title), lang.state(value));
    if let Some(message) = acknowledgement {
        let _ = writeln!(out, "{message}");
        return out;
    }

    let state = value["state"].as_str();
    if state == Some("scheduled") && !value["scheduled_at"].is_null() {
        let _ = writeln!(
            out,
            "{}  {}",
            lang.text("Scheduled for", "计划开始"),
            scalar("scheduled_at", &value["scheduled_at"])
        );
    }
    for question in items(&value["questions"]) {
        if let Some(prompt) = text(question, "prompt") {
            section(
                &mut out,
                lang.text("Waiting for your answer", "等你回答"),
                prompt,
            );
            for choice in items(&question["choices"]).filter_map(Value::as_str) {
                let _ = writeln!(out, "  - {}", clean(choice));
            }
            if let Some(question_id) = text(question, "id") {
                let _ = writeln!(
                    out,
                    "  ant3 board input {task_id} --question-id {} --text … --key …",
                    clean(question_id)
                );
            }
        }
    }
    if let Some(output) = text(&value["result"], "output")
        .or_else(|| value["result"].as_str().filter(|s| !s.trim().is_empty()))
    {
        section(&mut out, lang.text("Result", "结果"), output);
    } else if state == Some("interrupted") {
        section(
            &mut out,
            lang.text("Check before retrying", "重试前请核对"),
            lang.text(
                "The last step may have taken effect before the interruption.",
                "最后一步可能已生效，请先核对。",
            ),
        );
    } else if matches!(state, Some("failed" | "blocked")) {
        let reason = match value["error"].as_str() {
            Some("board_child_failed") => lang.text("A subtask failed.", "有子任务执行失败。"),
            Some("energy_exhausted") => {
                lang.text("The task used up its execution budget.", "执行预算已用完。")
            }
            _ => lang.text(
                "Inspect execution details with the command below.",
                "可用下方命令检查执行记录。",
            ),
        };
        section(&mut out, lang.text("What happened", "原因"), reason);
    }
    if matches!(state, Some("pending" | "running" | "waiting"))
        && let Some(progress) = text(&value["progress"], "message")
    {
        section(&mut out, lang.text("Latest progress", "最新进展"), progress);
    }
    if let Some(feedback) = items(&value["reviews"]).find_map(|review| text(review, "feedback")) {
        section(&mut out, lang.text("Review feedback", "验收意见"), feedback);
    }
    if let Some(output) = text(&value["previous_result"], "output") {
        section(&mut out, lang.text("Previous result", "上次结果"), output);
    }

    if let Some(instructions) = text(value, "instructions") {
        let (source, request) = task_reference(instructions)
            .map_or((None, instructions), |(source, request)| {
                (Some(source), request.trim())
            });
        if request != title {
            section(&mut out, lang.text("Request", "原始需求"), request);
        }
        if let Some(source) = source {
            let _ = writeln!(
                out,
                "\n{}  ant3 board show {}",
                lang.text("Original task", "原任务"),
                id(source)
            );
        }
    }
    if let Some(parent) = value["parent_id"].as_str() {
        let _ = writeln!(
            out,
            "\n{}  ant3 board show {}",
            lang.text("Parent task", "上级任务"),
            id(parent)
        );
    }
    if let Some(acceptance) = text(value, "acceptance").filter(|text| *text != NATIVE_ACCEPTANCE) {
        section(
            &mut out,
            lang.text("Acceptance criteria", "验收要求"),
            acceptance,
        );
    }
    if items(&value["attachments"]).next().is_some() {
        let _ = writeln!(
            out,
            "\n{}",
            lang.text("Input attachments (--position)", "输入附件（--position）")
        );
        for (index, attachment) in items(&value["attachments"]).enumerate() {
            let _ = writeln!(out, "  {index}  {}", scalar("name", &attachment["name"]));
        }
    }
    if (matches!(state, Some("running" | "waiting")) || value["review_state"] == "pending")
        && let Some(run) = text(value, "run_id")
    {
        let label = if value["review_state"] == "pending" {
            lang.text("Run ID for review", "验收用运行 ID")
        } else {
            lang.text("Current run ID", "当前运行 ID")
        };
        let _ = writeln!(out, "\n{label}  {}", clean(run));
    }
    let _ = writeln!(
        out,
        "\n{}  ant3 debug board {task_id}",
        lang.text("Execution details", "执行细节")
    );
    out
}

pub fn status(value: &Value) -> String {
    let lang = Language::terminal();
    let task_id = value["task_id"].as_str().map(id).unwrap_or_default();
    let mut out = format!("{} · {task_id}\n", lang.text("Task status", "任务状态"));
    if let Some(summary) = text(value, "summary") {
        out.push_str(&clean(summary));
        out.push('\n');
    }
    let _ = writeln!(
        out,
        "\n{}  ant3 board show {task_id}",
        lang.text("Task details", "任务详情")
    );
    out
}

fn items(value: &Value) -> impl Iterator<Item = &Value> {
    value.as_array().into_iter().flatten()
}

fn text<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value[key]
        .as_str()
        .map(str::trim)
        .filter(|text| !text.is_empty())
}

fn section(out: &mut String, heading: &str, body: &str) {
    let _ = writeln!(out, "\n{heading}");
    for line in clean(body).lines() {
        let _ = writeln!(out, "  {line}");
    }
}
