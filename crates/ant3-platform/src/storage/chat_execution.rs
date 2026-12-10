use serde::Serialize;
use serde_json::Value;

const DETAIL_LIMIT: usize = 4096;

#[derive(Serialize)]
pub(super) struct Action {
    kind: &'static str,
    title: String,
    status: Option<&'static str>,
    group: Option<String>,
    sections: Vec<Section>,
}

#[derive(Serialize)]
struct Section {
    label: &'static str,
    text: String,
    code: bool,
    append: bool,
}

impl Action {
    fn new(kind: &'static str, title: impl Into<String>) -> Self {
        Self {
            kind,
            title: title.into(),
            status: None,
            group: None,
            sections: Vec::new(),
        }
    }

    fn status(mut self, status: &'static str) -> Self {
        self.status = Some(status);
        self
    }

    fn group(mut self, scope: &str, id: Option<&str>) -> Self {
        self.group = id.map(|id| format!("{scope}/{id}"));
        self
    }

    fn section(mut self, label: &'static str, text: Option<&str>, code: bool) -> Self {
        if let Some(text) = text.filter(|text| !text.trim().is_empty()) {
            self.push_section(label, text, code, false);
        }
        self
    }

    fn push_section(&mut self, label: &'static str, text: &str, code: bool, append: bool) {
        let mut preview = text[..text.floor_char_boundary(text.len().min(DETAIL_LIMIT))].to_owned();
        if preview.len() < text.len() {
            preview.push_str("\n…");
        }
        self.sections.push(Section {
            label,
            text: preview,
            code,
            append,
        });
    }
}

fn error(value: &Value) -> Option<&str> {
    value
        .as_str()
        .or_else(|| value["message"].as_str())
        .or_else(|| value["code"].as_str())
}

fn outcome(exit: Option<i64>, failed: bool) -> &'static str {
    if failed || exit.is_some_and(|code| code != 0) {
        "failed"
    } else {
        "completed"
    }
}

fn tool_kind(name: &str) -> (&'static str, String) {
    let (kind, label) = match name {
        "bash" | "command_execution" | "exec_command" | "terminal" | "terminal.exec" => {
            ("command", "运行命令")
        }
        "read" | "read_file" | "platform.workspace.read" => ("file", "读取文件"),
        "write" | "write_file" | "platform.workspace.write" => ("file", "写入文件"),
        "edit" | "apply_patch" | "platform.workspace.edit" => ("file", "修改文件"),
        "platform.workspace.list" | "list_files" => ("file", "列出文件"),
        "platform.workspace.publish" => ("file", "发布成果"),
        "platform.colony_environment.search" | "search" | "web_search" => ("tool", "搜索"),
        "" => ("tool", "调用工具"),
        name => return ("tool", format!("调用 {name}")),
    };
    (kind, label.to_owned())
}

fn native_tool(kind: &str, data: &Value) -> Action {
    let completed = kind == "execution.tool_completed";
    let call = if completed { &data["call"] } else { data };
    let name = call["name"].as_str().unwrap_or_default();
    if matches!(name, "platform.board.claim" | "platform.board.read") {
        return Action::new("hidden", "");
    }
    let (role, title) = tool_kind(name);
    let arguments = &call["arguments"];
    let output = &data["output"]["content"];
    let exit = output["exit_code"].as_i64();
    let reason = error(&output["error"]);
    let status = if completed {
        outcome(exit, !output["error"].is_null())
    } else {
        "running"
    };
    let mut action = Action::new(role, title)
        .group("harness", call["id"].as_str())
        .status(status)
        .section("命令", arguments["command"].as_str(), true)
        .section(
            "路径",
            arguments["path"]
                .as_str()
                .or_else(|| output["path"].as_str()),
            true,
        )
        .section("查询", arguments["query"].as_str(), false)
        .section(
            "输出",
            output["stdout"]
                .as_str()
                .or_else(|| output["text"].as_str())
                .or_else(|| output["content"].as_str()),
            true,
        )
        .section("标准错误", output["stderr"].as_str(), true)
        .section(
            "错误",
            reason.or_else(|| {
                (status == "failed")
                    .then(|| output["message"].as_str())
                    .flatten()
            }),
            false,
        );
    if let Some(exit) = exit.filter(|exit| *exit != 0) {
        action.push_section("退出码", &exit.to_string(), true, false);
    }
    action
}

fn acp_tool(update: &Value, turn: &str) -> Action {
    let raw_input = &update["rawInput"];
    let raw_output = &update["rawOutput"];
    let meta = &update["_meta"];
    let command = raw_input["command"].as_str().or_else(|| {
        (update["kind"] == "execute" && raw_input["tool"].is_null())
            .then(|| update["title"].as_str())
            .flatten()
    });
    let name = raw_input["tool"]
        .as_str()
        .or_else(|| update["name"].as_str())
        .unwrap_or_default();
    let (role, fallback) = tool_kind(name);
    let (role, title) = match (command, update["kind"].as_str()) {
        (Some(_), _) => ("command", "运行命令".into()),
        (_, Some("read")) => ("file", "读取文件".into()),
        (_, Some("edit")) => ("file", "修改文件".into()),
        (_, Some("delete")) => ("file", "删除文件".into()),
        (_, Some("move")) => ("file", "移动文件".into()),
        (_, Some("search")) => ("tool", "搜索".into()),
        (_, Some("think")) => ("tool", "检查".into()),
        _ => (role, fallback),
    };
    let status = match update["status"].as_str() {
        Some("completed") => Some(outcome(
            raw_output["exit_code"]
                .as_i64()
                .or_else(|| meta["terminal_exit"]["exit_code"].as_i64()),
            !raw_output["error"].is_null(),
        )),
        Some("failed") => Some("failed"),
        Some("cancelled") => Some("cancelled"),
        Some("pending") => Some("pending"),
        Some("in_progress") => Some("running"),
        _ if update["sessionUpdate"] == "tool_call" => Some("running"),
        _ => None,
    };
    let mut action = Action::new(role, title)
        .group(turn, update["toolCallId"].as_str())
        .section(
            "详情",
            update["title"]
                .as_str()
                .filter(|text| Some(*text) != command),
            false,
        )
        .section("命令", command, true)
        .section("路径", raw_input["path"].as_str(), true)
        .section(
            "输出",
            raw_output
                .as_str()
                .or_else(|| raw_output["stdout"].as_str()),
            true,
        )
        .section("标准错误", raw_output["stderr"].as_str(), true)
        .section("错误", error(&raw_output["error"]), false);
    action.status = status;
    if let Some(content) = update["content"].as_array() {
        let texts = content
            .iter()
            .filter_map(|item| item["content"]["text"].as_str())
            .collect::<Vec<_>>()
            .join("\n");
        let paths = content
            .iter()
            .filter_map(|item| item["path"].as_str())
            .collect::<Vec<_>>()
            .join("\n");
        action = action
            .section("路径", Some(&paths), true)
            .section("输出", Some(&texts), true);
        for diff in content.iter().filter(|item| item["type"] == "diff") {
            action = action
                .section("修改前", diff["oldText"].as_str(), true)
                .section("修改后", diff["newText"].as_str(), true);
        }
    }
    if let Some(delta) = meta["terminal_output_delta"]["data"]
        .as_str()
        .filter(|text| !text.is_empty())
    {
        action.push_section("终端输出", delta, true, true);
    }
    if let Some(exit) = raw_output["exit_code"]
        .as_i64()
        .or_else(|| meta["terminal_exit"]["exit_code"].as_i64())
        .filter(|exit| *exit != 0)
    {
        action.push_section("退出码", &exit.to_string(), true, false);
        action.status = Some("failed");
    }
    action
}

fn plan(entries: &Value) -> String {
    entries
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|entry| {
            let text = entry["content"]
                .as_str()
                .or_else(|| entry["text"].as_str())?;
            let mark = match (entry["status"].as_str(), entry["completed"].as_bool()) {
                (Some("completed"), _) | (_, Some(true)) => "✓",
                (Some("in_progress"), _) => "◉",
                _ => "○",
            };
            Some(format!("{mark} {text}"))
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn available_commands(update: &Value) -> Action {
    let mut commands = Vec::new();
    for command in update["availableCommands"].as_array().into_iter().flatten() {
        let Some(name) = command["name"]
            .as_str()
            .map(str::trim)
            .filter(|name| !name.is_empty())
        else {
            continue;
        };
        let hint = command["input"]["hint"].as_str().unwrap_or_default();
        let invocation = format!("/{name} {hint}").trim_end().to_owned();
        let description = command["description"].as_str().unwrap_or_default();
        let entry = if description.is_empty() {
            invocation
        } else {
            format!("{invocation}\n{description}")
        };
        commands.push(entry);
    }
    Action::new("commands", format!("可用命令（{}）", commands.len())).section(
        "命令",
        Some(&commands.join("\n\n")),
        false,
    )
}

pub(super) fn project(kind: &str, body: &Value) -> Option<Action> {
    let data = &body["data"];
    let update = &body["update"];
    let turn = body["turn"].as_str().unwrap_or("acp");
    Some(match kind {
        "execution.tool_started" | "execution.tool_progress" | "execution.tool_completed" => {
            native_tool(kind, data)
        }
        "execution.command_started" | "execution.command_completed" => {
            let exit = body["exit_code"].as_i64();
            let status = match body["status"].as_str() {
                Some("declined") => "cancelled",
                Some("failed") => "failed",
                _ if kind == "execution.command_started" => "running",
                _ => outcome(exit, false),
            };
            Action::new("command", "运行命令")
                .group("command", body["id"].as_str())
                .status(status)
                .section("命令", body["command"].as_str(), true)
        }
        "execution.plan_updated" => Action::new("plan", "执行计划")
            .group("harness", Some("plan"))
            .section("步骤", Some(&plan(&body["steps"])), false),
        "execution.files_changed" => {
            let paths = body["paths"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join("\n");
            Action::new("file", "修改文件")
                .status(outcome(None, body["status"] == "failed"))
                .section("路径", Some(&paths), true)
        }
        "execution.acp_started" => Action::new(
            "activity",
            format!(
                "正在运行 {}",
                body["executor"].as_str().unwrap_or("外部智能体")
            ),
        ),
        "execution.acp_update" => match update["sessionUpdate"].as_str() {
            Some("tool_call" | "tool_call_update") => acp_tool(update, turn),
            Some("plan") => Action::new("plan", "执行计划")
                .group(turn, Some("plan"))
                .section("步骤", Some(&plan(&update["entries"])), false),
            Some("available_commands_update") => {
                available_commands(update).group(turn, Some("commands"))
            }
            _ => Action::new("hidden", ""),
        },
        "execution.acp_request" if body["method"] == "session/request_permission" => {
            let params = &body["params"];
            Action::new("permission", "请求权限").section(
                "操作",
                params["toolCall"]["title"].as_str(),
                false,
            )
        }
        "execution.acp_request" | "execution.acp_notification" | "execution.acp_result" => {
            Action::new("hidden", "")
        }
        "execution.acp_failed" if body["error"] == "acp_remote_error" => Action::new("hidden", ""),
        "execution.acp_error" | "execution.acp_failed" => Action::new("error", "执行未完成")
            .status("failed")
            .section("错误", error(&body["error"]), false),
        "execution.finished" if !data["error"].is_null() => Action::new("error", "执行未完成")
            .status("failed")
            .section("错误", error(&data["error"]), false),
        "execution.started" | "execution.model_started" | "execution.model_progress" => {
            Action::new("hidden", "")
        }
        "run.resumed" => Action::new("activity", "等待结束，继续执行"),
        "run.paused" => Action::new("activity", "执行已暂停，可以补充要求后继续"),
        "run.input_applied" => Action::new("activity", "已应用新的任务输入"),
        _ => return None,
    })
}
