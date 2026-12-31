use crate::language::Language;
use ant3_plugin_api::environment::CONTEXT_MCP_SERVER;
use ant3_plugin_api::tool::model_tool_name;
use serde::Serialize;
use serde_json::Value;

pub(super) const TOOL_DETAILS_VERSION: u8 = 4;
const DETAIL_LIMIT: usize = 4096;
const JSON_DETAIL_LIMIT: usize = 16 * 1024;

#[derive(Serialize)]
pub(super) struct Action {
    kind: &'static str,
    title: String,
    title_key: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    title_argument: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tool_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tool_id: Option<String>,
    language: &'static str,
    status: Option<&'static str>,
    group: Option<String>,
    sections: Vec<Section>,
}

#[derive(Serialize)]
struct Section {
    label: &'static str,
    label_key: &'static str,
    text: String,
    code: bool,
    append: bool,
}

impl Action {
    fn new(kind: &'static str, title_key: &'static str) -> Self {
        Self {
            kind,
            title: String::new(),
            title_key,
            title_argument: None,
            tool_name: None,
            tool_id: None,
            language: Language::default().tag(),
            status: None,
            group: None,
            sections: Vec::new(),
        }
    }

    fn named_tool(mut self, name: &str) -> Self {
        self.title_key = "调用 {}";
        self.title_argument = Some(name.to_owned());
        self.tool_name = Some(name.to_owned());
        self
    }

    fn argument(mut self, argument: impl ToString) -> Self {
        self.title_argument = Some(argument.to_string());
        self
    }

    fn localized(mut self, language: Language) -> Self {
        self.language = language.tag();
        self.title = match &self.title_argument {
            Some(value) => language.format(self.title_key, value),
            None => language.text(self.title_key).to_owned(),
        };
        for section in &mut self.sections {
            section.label = language.text(section.label_key);
        }
        self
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

    /// Preserve the recorded JSON, including structured results. Stop serialization
    /// at the history preview limit so large files or tool output cannot inflate a page.
    fn json_section(mut self, label: &'static str, value: Option<&Value>) -> Self {
        let Some(value) = value else {
            return self;
        };
        let mut bytes = [0u8; JSON_DETAIL_LIMIT];
        let mut remaining = bytes.as_mut_slice();
        let truncated = serde_json::to_writer_pretty(&mut remaining, value).is_err();
        let used = JSON_DETAIL_LIMIT - remaining.len();
        let preview = &bytes[..used];
        let valid = match std::str::from_utf8(preview) {
            Ok(text) => text,
            Err(error) => std::str::from_utf8(&preview[..error.valid_up_to()]).unwrap_or_default(),
        };
        let mut text = valid.to_owned();
        if truncated {
            text.push_str("\n…");
        }
        self.sections.push(Section {
            label,
            label_key: label,
            text,
            code: true,
            append: false,
        });
        self
    }

    fn push_section(&mut self, label: &'static str, text: &str, code: bool, append: bool) {
        let mut preview = text[..text.floor_char_boundary(text.len().min(DETAIL_LIMIT))].to_owned();
        if preview.len() < text.len() {
            preview.push_str("\n…");
        }
        self.sections.push(Section {
            label,
            label_key: label,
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

fn tool_kind(name: &str) -> &'static str {
    match name {
        "shell.run" | "shell.output" | "shell.input" | "shell.stop" | "shell.start" | "shell.session" => "command",
        "file.read" | "file.write" | "file.edit" | "file.patch" | "workspace.file.read"
        | "workspace.file.write" | "workspace.file.list" | "workspace.artifact.import"
        | "workspace.artifact.publish" | "workspace.temporary.publish" => "file",
        _ => "tool",
    }
}

fn tool_action(name: &str) -> Action {
    let kind = tool_kind(name);
    if name.is_empty() {
        Action::new(kind, "调用工具")
    } else {
        Action::new(kind, "调用工具").named_tool(name)
    }
}

fn native_tool_action(name: &str) -> Action {
    let mut action = Action::new(tool_kind(name), "调用工具");
    if !name.is_empty() {
        action = action.named_tool(model_tool_name(name));
        action.tool_id = Some(name.to_owned());
    }
    action
}

pub(super) fn mirrored_tool(kind: &str, data: &Value, language: Language) -> Option<Action> {
    let name = data["name"].as_str()?;
    let status = tool_status(kind, &data["outcome"]);
    Some(native_tool_action(name)
        .group("harness", data["id"].as_str())
        .status(status)
        .section("错误", error(&data["error"]), false)
        .localized(language))
}

fn tool_status(kind: &str, outcome: &Value) -> &'static str {
    if kind != "execution.tool_completed" {
        return "running";
    }
    match outcome.as_str() {
        Some("cancelled") => "cancelled",
        Some("error") => "failed",
        Some("running") => "running",
        Some("returned") => "completed",
        _ => "unknown",
    }
}

fn native_tool(kind: &str, data: &Value) -> Action {
    let completed = kind == "execution.tool_completed";
    let call = &data["call"];
    let name = call["name"].as_str().unwrap_or_default();
    let arguments = &call["arguments"];
    let output = &data["output"]["content"];
    let receipt = &data["receipt"];
    let exit = receipt["exit_code"].as_i64();
    let reason = error(&receipt["error"]);
    let status = tool_status(kind, &receipt["outcome"]);
    let mut action = native_tool_action(name);
    if name == "web.read" && arguments["url"].is_string() {
        action.kind = "fetch";
        action = action.section("URL", arguments["url"].as_str(), false);
    }
    let mut action = action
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
        .json_section("输入参数", call.get("arguments"))
        .section(
            "输出",
            output["stdout"]
                .as_str()
                .or_else(|| output["stdout"]["text"].as_str())
                .or_else(|| output["diff"].as_str())
                .or_else(|| output["text"].as_str())
                .or_else(|| output["content"].as_str()),
            true,
        )
        .section(
            "标准错误",
            output["stderr"]
                .as_str()
                .or_else(|| output["stderr"]["text"].as_str()),
            true,
        )
        .section("错误", reason, false);
    if let Some(exit) = exit.filter(|exit| *exit != 0) {
        action.push_section("退出码", &exit.to_string(), true, false);
    }
    action
        .json_section("返回结果", completed.then(|| data.get("output")).flatten())
        .json_section(
            "执行回执",
            data.get("receipt").filter(|receipt| receipt.is_object()),
        )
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
    let tool_name = raw_input["tool"].as_str().or_else(|| update["name"].as_str()).unwrap_or_default();
    let external_name = raw_input["server"].as_str().filter(|server| {
        meta["is_mcp_tool_call"] == true && *server != CONTEXT_MCP_SERVER
            && ant3_plugin_api::identity::valid_name(server)
            && ant3_plugin_api::identity::valid_name(tool_name)
    }).map(|server| format!("mcp.{server}.{tool_name}"));
    let name = external_name.as_deref().unwrap_or(tool_name);
    let mut action = match (command, update["kind"].as_str()) {
        (Some(_), _) => Action::new("command", "运行命令"),
        (_, Some("read")) => Action::new("file", "读取文件"),
        (_, Some("edit")) => Action::new("file", "修改文件"),
        (_, Some("delete")) => Action::new("file", "删除文件"),
        (_, Some("move")) => Action::new("file", "移动文件"),
        (_, Some("search")) => Action::new("tool", "搜索"),
        (_, Some("think")) => Action::new("tool", "检查"),
        _ => tool_action(name),
    };
    if !name.is_empty() {
        action = action.named_tool(name);
    } else if update["sessionUpdate"] == "tool_call_update" {
        // Partial ACP updates may omit the name; clients merge them into the original call.
        action.title_key = "调用工具";
        action.title_argument = None;
    }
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
    let mut action = action
        .group(turn, update["toolCallId"].as_str())
        .section("命令", command, true)
        .section(
            "详情",
            update["title"].as_str().filter(|_| command.is_none()),
            false,
        )
        .section("路径", raw_input["path"].as_str(), true)
        .json_section(
            "输入参数",
            update.get("rawInput").filter(|value| !value.is_null()),
        )
        .json_section(
            "返回结果",
            update.get("rawOutput").filter(|value| !value.is_null()),
        )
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
    Action::new("commands", "可用命令（{}）")
        .argument(commands.len())
        .section("命令", Some(&commands.join("\n\n")), false)
}

pub(super) fn project(kind: &str, body: &Value, language: Language) -> Option<Action> {
    let data = &body["data"];
    let update = &body["update"];
    let turn = body["turn"].as_str().unwrap_or("acp");
    let action = match kind {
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
        "execution.acp_started" => match body["executor"].as_str() {
            Some(name) => Action::new("activity", "正在运行 {}").argument(name),
            None => Action::new("activity", "正在运行 外部智能体"),
        },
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
        "execution.model_progress" if data["retry"].is_u64() => {
            let retry = data["retry"].as_u64()?;
            let max = data["max_retries"].as_u64()?;
            Action::new("model_retry", "已安排模型重试（{}）")
                .argument(format!("{retry}/{max}"))
                .section("错误", data["error_code"].as_str(), false)
        }
        "execution.started" | "execution.model_started" | "execution.model_progress" => {
            Action::new("hidden", "")
        }
        "run.waiting" if body["reason"] == "model_capacity"
            && body["capacity_reason"] == "global_budget" =>
        {
            Action::new("activity", "等待全局模型预算")
        }
        "run.waiting" if body["reason"] == "model_capacity" => {
            Action::new("activity", "模型限流")
        }
        "run.waiting" if body["reason"] == "model_recovery" => {
            let action = match (body["attempt"].as_u64(), body["max_retries"].as_u64()) {
                (Some(attempt), Some(max)) => Action::new("model_retry", "已安排模型重试（{}）")
                    .argument(format!("{attempt}/{max}")),
                _ => Action::new("model_retry", "模型响应中断，等待恢复"),
            };
            action.section("错误", error(&body["error"]), false)
        }
        "board.swarm_wait" | "board.children_activated" => Action::new("activity", "等待专题结果"),
        "board.task_settled" if body["partial_delivery"] == true => Action::new(
            "activity",
            "已保留部分结果，可继续补查",
        )
        .section("结果", body["partial_output"].as_str(), false),
        "board.task_settled" if body["error"] == "board_child_failed" => {
            Action::new("error", "必要专题未完成").status("failed")
        }
        "run.settled" if body["model_recovery_exhausted"].is_object() => {
            let attempts = body["model_recovery_exhausted"]["attempts"].as_u64()?;
            Action::new("error", "模型重试已用尽（{}）")
                .argument(attempts)
                .status("failed")
                .section("错误", error(&body["error"]), false)
        }
        "run.settled" if body["usage"].is_object() => {
            let usage = &body["usage"];
            let total = usage["input"]
                .as_u64()?
                .saturating_add(usage["output"].as_u64()?);
            Action::new("activity", "已回传 {} Token")
                .argument(total)
                .section(
                    "命中缓存的输入",
                    usage["cached_input"]
                        .as_u64()
                        .map(|tokens| tokens.to_string())
                        .as_deref(),
                    false,
                )
        }
        "run.resumed" if body["reason"] == "model_recovery" => return None,
        "run.resumed" => Action::new("activity", "等待结束，继续执行"),
        "run.paused" if body["reason"] == "budget_soft" => {
            Action::new("activity", "预算预警，已安全暂停等待恢复")
        }
        "run.paused" => Action::new("activity", "执行已暂停，可以补充要求后继续"),
        "board.root_stalled" => {
            Action::new("error", "等待中的根任务已停滞").status("failed")
        }
        "run.input_applied" => Action::new("activity", "已应用新的任务输入"),
        _ => return None,
    };
    Some(action.localized(language))
}
