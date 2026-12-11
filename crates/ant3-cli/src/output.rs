use crate::task_output::{self, Language};
use ant3_cli::client::{ClientResult, Command, PlatformClient};
use chrono::DateTime;
use clap::ValueEnum;
use serde_json::Value;
use std::{
    fmt::Write as _,
    io::{self, Write as _},
    path::Path,
    time::Duration,
};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

#[derive(Clone, Copy, Default, ValueEnum)]
pub enum Mode {
    #[default]
    Human,
    Ai,
}

impl Mode {
    pub fn name(self) -> &'static str {
        match self {
            Self::Human => "human",
            Self::Ai => "ai",
        }
    }

    pub fn is_json(self) -> bool {
        matches!(self, Self::Ai)
    }

    pub fn load(data_dir: &Path) -> ClientResult<Self> {
        let path = ant3_storage::database::path(data_dir);
        if !path.try_exists()? {
            return Ok(Self::Human);
        }
        let db = rusqlite::Connection::open_with_flags(
            path,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )?;
        db.busy_timeout(Duration::from_secs(5))?;
        let exists: bool = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name='cli_preferences')",
            [],
            |row| row.get(0),
        )?;
        if !exists {
            return Ok(Self::Human);
        }
        use rusqlite::OptionalExtension as _;
        let value: Option<String> = db
            .query_row(
                "SELECT value FROM cli_preferences WHERE key='output_mode'",
                [],
                |row| row.get(0),
            )
            .optional()?;
        Ok(Self::from_str(value.as_deref().unwrap_or("human"), false)?)
    }

    pub fn save(self, data_dir: &Path) -> ClientResult<()> {
        if !data_dir.is_dir() {
            return Err(format!(
                "No Ant³ data directory at {}. Use an existing --data-dir or start Ant³ first.",
                data_dir.display()
            )
            .into());
        }
        let mut db = ant3_storage::database::open(data_dir)?;
        let tx = db.transaction()?;
        tx.execute(
            "CREATE TABLE IF NOT EXISTS cli_preferences (key TEXT PRIMARY KEY, value TEXT NOT NULL)",
            [],
        )?;
        tx.execute(
            "INSERT INTO cli_preferences (key,value) VALUES ('output_mode',?1)
             ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            [self.name()],
        )?;
        Ok(tx.commit()?)
    }

    pub fn write(self, value: &Value, human: impl FnOnce() -> String) -> ClientResult<()> {
        let mut stdout = io::stdout().lock();
        if self.is_json() {
            serde_json::to_writer(&mut stdout, value)?;
            writeln!(stdout)?;
        } else {
            stdout.write_all(human().as_bytes())?;
        }
        Ok(stdout.flush()?)
    }

    pub fn detail(self, title: &str, value: Value) -> ClientResult<()> {
        self.write(&value, || {
            let mut result = format!("{title}\n");
            detail(&mut result, &value, 2);
            result
        })
    }

    pub fn task(self, value: Value, acknowledgement: Option<&str>) -> ClientResult<()> {
        self.write(&value, || task_output::task(&value, acknowledgement))
    }

    pub fn table(self, table: Table, value: Value) -> ClientResult<()> {
        self.write(&value, || table.render(&value))
    }

    pub async fn execute(self, client: &PlatformClient, command: Command) -> ClientResult<()> {
        use Command::*;
        let lang = Language::terminal();
        let (table, title) = match &command {
            BoardShow { .. } => return self.task(client.execute(command).await?, None),
            BoardStatus { .. } => {
                let value = client.execute(command).await?;
                return self.write(&value, || task_output::status(&value));
            }
            BoardPublish { .. }
            | BoardInput { .. }
            | BoardControl { .. }
            | BoardCancel { .. }
            | BoardReview { .. } => {
                let acknowledgement = match &command {
                    BoardPublish { .. } => lang.text("Published to the board.", "已发布到任务板。"),
                    BoardInput { .. } => {
                        lang.text("Your message was recorded.", "已记录你的补充。")
                    }
                    BoardControl { pause: true, .. } => {
                        lang.text("Pause request recorded.", "已记录暂停请求。")
                    }
                    BoardControl { .. } => {
                        lang.text("Resume request recorded.", "已记录恢复请求。")
                    }
                    BoardCancel { .. } => lang.text("Cancellation processed.", "已处理取消请求。"),
                    _ => lang.text("Review recorded.", "已记录验收意见。"),
                };
                return self.task(client.execute(command).await?, Some(acknowledgement));
            }
            BoardList => (Some(Table::Tasks), ""),
            MessagesList { .. } => (Some(Table::Messages), ""),
            FleetsList => (Some(Table::Fleets), ""),
            InstancesList => (Some(Table::Instances), ""),
            RunsList => (Some(Table::Runs), ""),
            PresetsList => (Some(Table::Presets), ""),
            ModelsList => (Some(Table::Services), ""),
            ModelsDiscover { .. } => (Some(Table::Models), ""),
            DeliveriesWork { .. } => (Some(Table::Work), ""),
            DeliveriesFiles { .. } => (Some(Table::Files), ""),
            EventsTail | EventsList { .. } => (Some(Table::Events), ""),
            MessagesShow { .. } => (None, "Message"),
            MessagesSend { .. } => (None, "Message receipt"),
            MessagesAction { .. } => (None, "Message action receipt"),
            FleetsShow { .. } => (None, "Fleet"),
            FleetsCreate { .. } | FleetsScale { .. } | FleetsTerminate { .. } => {
                (None, "Fleet operation receipt")
            }
            InstancesAction { .. } => (None, "Instance action receipt"),
            InstancesSession { .. } => (None, "Instance session"),
            RunsShow { .. } => (None, "Run"),
            RunsCancel { .. } => (None, "Run cancellation"),
            PresetsPublish { .. } => (None, "Preset published"),
            PresetsConfigure { .. } => (None, "Preset configured"),
            PresetsRetire { .. } => (None, "Preset retired"),
            OperationsShow { .. } => (None, "Operation"),
            SettingsShow => (None, "Daemon settings"),
            SettingsCatalog => (None, "Daemon catalog"),
            SettingsUpdate { .. } => (None, "Daemon settings updated"),
            ModelsSave { .. } => (Some(Table::Services), "Model service saved"),
            ModelsDefault { .. } => (Some(Table::Services), "Default model service updated"),
            ModelsRemove { .. } => (Some(Table::Services), "Model service removed"),
            ModelsTest { .. } => (None, "Model connection verified"),
            ArtifactShow { .. } => (None, "Delivered file"),
            Snapshot => (None, "Daemon snapshot"),
            BoardEnergy { .. } => (None, "Task energy"),
            BoardTraces { .. } => (None, "Task traces"),
            SwarmPool => (None, "Colony pool"),
            PresetExperience => (None, "Preset experience"),
            WorkspaceCatalog => (Some(Table::Workspaces), ""),
            WorkspaceDirectory { .. } => (Some(Table::WorkspaceEntries), ""),
            WorkspaceFile { .. } => (None, "Workspace file"),
        };
        let value = client.execute(command).await?;
        match table {
            Some(table) if title.is_empty() => self.table(table, value),
            Some(table) => self.write(&value, || format!("{title}\n\n{}", table.render(&value))),
            None => self.detail(title, value),
        }
    }
}

#[derive(Clone, Copy)]
pub enum Table {
    Tasks,
    Messages,
    Fleets,
    Instances,
    Runs,
    Presets,
    Services,
    Models,
    Work,
    Files,
    Events,
    Sharing,
    WorkspaceEntries,
    Workspaces,
}

type Column = (&'static str, &'static str, usize);

impl Table {
    fn columns(self, lang: Language) -> (&'static str, &'static str, &'static [Column]) {
        match self {
            Self::Tasks if lang.is_chinese() => (
                "tasks",
                "任务",
                &[
                    ("任务 ID", "/id", 0),
                    ("状态", "/state", 0),
                    ("标题", "/title", 48),
                ],
            ),
            Self::Tasks => (
                "tasks",
                "tasks",
                &[
                    ("Task ID", "/id", 0),
                    ("Status", "/state", 0),
                    ("Title", "/title", 48),
                ],
            ),
            Self::Messages => (
                "messages",
                "messages",
                &[
                    ("Seq", "/seq", 0),
                    ("Message ID", "/id", 0),
                    ("Delivery", "/delivery_state", 0),
                    ("Recipient", "/recipient_id", 0),
                    ("Message", "/text_preview", 35),
                ],
            ),
            Self::Fleets if lang.is_chinese() => (
                "fleets",
                "fleets",
                &[
                    ("蚁种", "/preset_name", 34),
                    ("状态", "/state", 0),
                    ("模式", "/mode", 0),
                    ("当前 / 目标", "/current_count", 0),
                    ("实例池 ID", "/id", 0),
                ],
            ),
            Self::Fleets => (
                "fleets",
                "fleets",
                &[
                    ("Preset", "/preset_name", 34),
                    ("Status", "/state", 0),
                    ("Mode", "/mode", 0),
                    ("Live / target", "/current_count", 0),
                    ("Fleet ID", "/id", 0),
                ],
            ),
            Self::Instances => (
                "instances",
                "instances",
                &[
                    ("Instance ID", "/id", 0),
                    ("State", "/state", 0),
                    ("Preset", "/preset_name", 34),
                    ("Version", "/preset_version", 16),
                    ("Fleet ID", "/fleet_id", 0),
                ],
            ),
            Self::Runs => (
                "runs",
                "runs",
                &[
                    ("Run ID", "/id", 0),
                    ("State", "/state", 0),
                    ("Instance ID", "/instance_id", 0),
                    ("Created (UTC)", "/created_at", 0),
                ],
            ),
            Self::Presets => (
                "presets",
                "presets",
                &[
                    ("Preset", "/name", 0),
                    ("Version", "/version", 0),
                    ("Purpose", "/definition/purpose", 55),
                ],
            ),
            Self::Services => (
                "model_services",
                "model services",
                &[
                    ("Service ID", "/id", 0),
                    ("Name", "/name", 30),
                    ("Protocol", "/protocol", 0),
                    ("Default", "/is_default", 0),
                    ("Model", "/default_model", 40),
                ],
            ),
            Self::Models => ("", "models", &[("Model", "", 0)]),
            Self::Work => (
                "items",
                "completed tasks",
                &[
                    ("Task ID", "/id", 0),
                    ("Review", "/review_state", 0),
                    ("Audit", "/audit_state", 0),
                    ("Title", "/title", 42),
                ],
            ),
            Self::Files => (
                "items",
                "delivered files",
                &[
                    ("File ID", "/id", 0),
                    ("Kind", "/kind", 0),
                    ("Bytes", "/bytes", 0),
                    ("Name", "/name", 50),
                ],
            ),
            Self::Events => (
                "events",
                "events",
                &[
                    ("Seq", "/seq", 0),
                    ("Time (UTC)", "/at", 0),
                    ("Event", "/kind", 0),
                    ("Subject", "/subject", 0),
                    ("Details", "/data", 62),
                ],
            ),
            Self::WorkspaceEntries => (
                "entries",
                "workspace entries",
                &[
                    ("Type", "/kind", 0),
                    ("Bytes", "/bytes", 0),
                    ("Readable", "/readable", 0),
                    ("Path", "/path", 0),
                ],
            ),
            Self::Workspaces => (
                "instances",
                "instance workspaces",
                &[
                    ("Instance ID", "/id", 0),
                    ("State", "/state", 0),
                    ("Preset", "/preset_name", 34),
                    ("Files", "/artifact_count", 0),
                ],
            ),
            Self::Sharing => (
                "",
                "invitations or paired devices",
                &[
                    ("ID", "/id", 0),
                    ("Type", "/client", 0),
                    ("Role", "/worker", 0),
                    ("Expires (UTC)", "/expires_at", 0),
                    ("Name", "/name", 32),
                ],
            ),
        }
    }

    fn render(self, value: &Value) -> String {
        let lang = Language::terminal();
        let (key, label, columns) = self.columns(lang);
        let items = if key.is_empty() || value.is_array() {
            value
        } else {
            &value[key]
        };
        let Some(items) = items.as_array() else {
            let mut result = format!("{label}\n");
            detail(&mut result, value, 2);
            return result;
        };
        let mut result = if items.is_empty() {
            if matches!(self, Self::Tasks) {
                lang.text("No tasks.\n", "暂无任务。\n").to_owned()
            } else {
                format!("No {label}.\n")
            }
        } else {
            let mut rows: Vec<Vec<String>> =
                vec![columns.iter().map(|(name, _, _)| (*name).into()).collect()];
            rows.extend(items.iter().map(|item| {
                columns
                    .iter()
                    .map(|(_, pointer, limit)| {
                        let field = item.pointer(pointer).unwrap_or(&Value::Null);
                        let text = match (self, *pointer, field) {
                            (Self::Tasks, "/state", _) => lang.state(item).into(),
                            (Self::Fleets, "/state", Value::String(state)) => {
                                match state.as_str() {
                                    "completed" => lang.text("Batch ended", "批次已结束"),
                                    "active" => lang.text("Active", "运行中"),
                                    "provisioning" => {
                                        lang.text("Preparing instances", "正在准备实例")
                                    }
                                    "draining" => {
                                        lang.text("Finishing active runs", "等待现有运行结束")
                                    }
                                    "terminated" => lang.text("Terminated", "已关闭"),
                                    _ => state,
                                }
                                .into()
                            }
                            (Self::Fleets, "/mode", Value::String(mode)) => match mode.as_str() {
                                "finite" => lang.text("One-time", "一次性"),
                                "maintain" => lang.text("Maintained", "常驻补位"),
                                _ => mode,
                            }
                            .into(),
                            (Self::Fleets, "/current_count", _) => format!(
                                "{} / {}",
                                scalar("current_count", field),
                                scalar("desired_count", &item["desired_count"]),
                            ),

                            (Self::Sharing, "/client", Value::Bool(true)) => "Device".into(),
                            (Self::Sharing, "/client", Value::Bool(false)) => "Invitation".into(),
                            (Self::Sharing, "/worker", Value::Bool(true)) => "Worker".into(),
                            (Self::Sharing, "/worker", Value::Bool(false)) => "App".into(),
                            (Self::Events, "/data", Value::Object(fields)) => fields
                                .iter()
                                .filter(|(_, value)| {
                                    !value.is_null() && !value.is_array() && !value.is_object()
                                })
                                .map(|(key, value)| {
                                    format!(
                                        "{}: {}",
                                        clean(key).replace('_', " "),
                                        scalar(key, value)
                                    )
                                })
                                .collect::<Vec<_>>()
                                .join(" · "),
                            _ => scalar(pointer.rsplit('/').next().unwrap_or(""), field),
                        };
                        let single_line = text.split_whitespace().collect::<Vec<_>>().join(" ");
                        clip(&single_line, *limit)
                    })
                    .collect()
            }));
            let mut widths = vec![0; columns.len()];
            for row in &rows {
                for (width, cell) in widths.iter_mut().zip(row) {
                    *width = (*width).max(cell.width());
                }
            }
            let mut result = String::new();
            for (index, row) in rows.iter().enumerate() {
                for ((cell, width), last) in row.iter().zip(&widths).zip(1..=widths.len()) {
                    result.push_str(cell);
                    if last < widths.len() {
                        result.extend(std::iter::repeat_n(' ', width - cell.width() + 2));
                    }
                }
                result.push('\n');
                if index == 0 {
                    let _ = writeln!(
                        result,
                        "{}",
                        widths
                            .iter()
                            .map(|width| "-".repeat(*width))
                            .collect::<Vec<_>>()
                            .join("  ")
                    );
                }
            }
            result
        };
        if let Self::WorkspaceEntries = self {
            let path = value["path"]
                .as_str()
                .filter(|path| !path.is_empty())
                .unwrap_or(".");
            result.insert_str(0, &format!("Workspace directory {}\n\n", clean(path)));
            if value["truncated"] == true {
                result.push_str(
                    "\nShowing the first 200 entries. Use --path to browse a subdirectory.\n",
                );
            }
        }
        if let Self::Workspaces = self
            && value["configured"] == false
        {
            result.insert_str(0, "Local workspaces are unavailable.\n\n");
        }
        if let Self::Events = self
            && let Some(seq) = items.last().and_then(|item| item["seq"].as_i64())
        {
            let _ = writeln!(result, "\nContinue after: --after {seq}");
        }
        if let Some(cursor) = value.get("next_before").and_then(Value::as_i64) {
            let _ = writeln!(result, "\nOlder results: --before {cursor}");
        }
        if let Some(cursor) = value.get("next_cursor").and_then(Value::as_i64) {
            let _ = writeln!(result, "\nContinue after: --after {cursor}");
        }
        if let Self::Services = self
            && let Some(configured) = value.get("model_configured").and_then(Value::as_bool)
        {
            let status = if configured {
                "available"
            } else {
                "unavailable"
            };
            let _ = writeln!(result, "\nDefault model: {status}");
        }
        result
    }
}

fn clip(text: &str, limit: usize) -> String {
    if limit == 0 || text.width() <= limit {
        return text.into();
    }
    let mut width = 0;
    let mut clipped = String::new();
    for ch in text.chars() {
        width += ch.width().unwrap_or(0);
        if width >= limit {
            break;
        }
        clipped.push(ch);
    }
    clipped.push('…');
    clipped
}

pub(crate) fn clean(text: &str) -> String {
    text.chars()
        .map(|ch| match ch {
            '\t' => ' ',
            '\n' => ch,
            _ if ch.is_control() => '�',
            _ => ch,
        })
        .collect()
}

pub(crate) fn scalar(key: &str, value: &Value) -> String {
    match value {
        Value::Null => "—".into(),
        Value::Bool(true) => "yes".into(),
        Value::Bool(false) => "no".into(),
        Value::String(text) if text.is_empty() => "—".into(),
        Value::String(text)
            if matches!(key, "id" | "task_id" | "root_id" | "parent_id" | "subject") =>
        {
            clean(task_output::id(text))
        }
        Value::String(text) => clean(text),
        Value::Number(number) => {
            if (key.ends_with("_at") || key == "at" || key == "last_seen")
                && let Some(value) = number.as_i64()
                && value > 0
            {
                // Sharing timestamps are seconds. Runtime timestamps are milliseconds.
                let date = if value < 100_000_000_000 {
                    DateTime::from_timestamp(value, 0)
                } else {
                    DateTime::from_timestamp_millis(value)
                };
                if let Some(date) = date {
                    return date.format("%Y-%m-%d %H:%M:%SZ").to_string();
                }
            }
            number.to_string()
        }
        _ => "—".into(),
    }
}

fn detail(out: &mut String, value: &Value, indent: usize) {
    match value {
        Value::Object(fields) if !fields.is_empty() => {
            // Put the identifiers, main state and human-authored content before supporting data.
            const FIRST: &[&str] = &[
                "title",
                "id",
                "task_id",
                "run_id",
                "operation_id",
                "state",
                "status",
                "review_state",
                "name",
                "instructions",
                "summary",
                "output",
                "result",
                "text",
                "content",
            ];
            let ordered = FIRST
                .iter()
                .filter_map(|key| fields.get(*key).map(|value| (*key, value)));
            let remaining = fields
                .iter()
                .filter(|(key, _)| !FIRST.contains(&key.as_str()))
                .map(|(key, value)| (key.as_str(), value));
            for (key, value) in ordered
                .chain(remaining)
                .filter(|(_, value)| !value.is_null())
            {
                let mut label = clean(key).replace(['_', '\n'], " ");
                if let Some(ch) = label.get_mut(..1) {
                    ch.make_ascii_uppercase();
                }
                if value.is_object() || value.is_array() {
                    let _ = writeln!(out, "{:indent$}{label}", "");
                    detail(out, value, indent + 2);
                } else {
                    let text = scalar(key, value);
                    let mut lines = text.split('\n');
                    let _ = writeln!(out, "{:indent$}{label}: {}", "", lines.next().unwrap_or(""));
                    for line in lines {
                        let _ = writeln!(out, "{:width$}{line}", "", width = indent + 2);
                    }
                }
            }
        }
        Value::Array(items) if !items.is_empty() => {
            for (index, item) in items.iter().enumerate() {
                if item.is_object() || item.is_array() {
                    let _ = writeln!(out, "{:indent$}{}.", "", index + 1);
                    detail(out, item, indent + 2);
                } else {
                    detail(out, item, indent);
                }
            }
        }
        Value::Array(_) | Value::Object(_) => {
            let _ = writeln!(out, "{:indent$}None", "");
        }
        _ => {
            for line in scalar("", value).split('\n') {
                let _ = writeln!(out, "{:indent$}{line}", "");
            }
        }
    }
}
