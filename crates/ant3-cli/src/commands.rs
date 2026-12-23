const CLI_INPUT_BYTES: usize = ant3_server::limits::HTTP_JSON_BYTES;

use crate::output::Mode;
use ant3_cli::client::{ClientResult, Command, PlatformClient};
use clap::{Args, Subcommand, ValueEnum};
use serde::de::DeserializeOwned;
use std::{
    io::{self, Read},
    path::{Path, PathBuf},
};

#[derive(Args)]
pub struct Connection {
    /// Loopback port of the Ant³ daemon.
    #[arg(long, default_value = "7333", global = true)]
    pub port: u16,
}
impl Connection {
    pub fn client(&self, data_dir: &Path) -> ClientResult<PlatformClient> {
        PlatformClient::local(self.port, data_dir)
    }
}
pub(crate) fn data_dir(explicit: Option<&Path>, use_desktop: bool) -> ClientResult<PathBuf> {
    if let Some(path) = explicit {
        return Ok(path.to_path_buf());
    }
    if let Some(path) = std::env::var_os("ANT3_DATA_DIR").filter(|path| !path.is_empty()) {
        return Ok(path.into());
    }
    let local = PathBuf::from(".ant3");
    if local.join("token").is_file()
        || local.join("ant3.db").is_file()
        || local.join("platform.sqlite").is_file()
    {
        return Ok(local);
    }
    let Some(home) = std::env::home_dir() else {
        return Err("Cannot resolve the Ant³ data directory. Pass --data-dir.".into());
    };
    let user = home.join(".ant3");
    if cfg!(target_os = "macos") {
        let desktop = home.join("Library/Application Support/Ant3");
        if desktop.join("token").is_file() {
            if use_desktop {
                return Ok(desktop);
            }
            if desktop.join("workspaces").read_link().ok().as_ref() == Some(&user) {
                return Err("~/.ant3 is the desktop workspace. Pass a separate --data-dir for the standalone daemon.".into());
            }
        }
    }
    Ok(user)
}

macro_rules! resource {
    ($args:ident, $action:ident { $($variants:tt)* }) => {
        #[derive(Args)]
        pub struct $args {
            #[command(flatten)]
            connection: Connection,
            #[command(subcommand)]
            action: $action,
        }
        #[derive(Subcommand)]
        enum $action { $($variants)* }
    };
}
resource!(BoardArgs, BoardAction {
    /// List tasks on the shared board.
    List,
    /// Read the task, its result, and its review history.
    Show { id: String },
    /// Publish a task for automatic routing. Reuse the same key when retrying.
    Publish {
        /// JSON task request. Use "-" to read from stdin.
        #[arg(long)]
        file: PathBuf,
        /// Stable request key for retries.
        #[arg(long)]
        key: String,
        /// Attach a file. Repeat this option for multiple files.
        #[arg(long, value_name = "PATH")]
        attach: Vec<PathBuf>,
    },
    /// Download an input attachment from a task.
    Attachment {
        id: String,
        /// Attachment position reported by board show.
        #[arg(long)]
        position: u32,
        /// Destination file. It must not already exist.
        #[arg(long)]
        output: PathBuf,
    },
    /// Cancel a task and its outstanding descendants.
    Cancel { id: String },
    /// Accept a completed Run or request changes with feedback.
    Review {
        id: String,
        /// JSON review with run_id, decision, and feedback. Use "-" for stdin.
        #[arg(long)]
        file: PathBuf,
        /// Stable request key for retries.
        #[arg(long)]
        key: String,
    },
    /// Read the current Run, pending question, and task input status.
    Status { id: String },
    /// Add instructions to a running task or answer a specific question.
    Input {
        id: String,
        /// Message or answer to send.
        #[arg(long)]
        text: String,
        /// ID of the pending question to answer.
        #[arg(long)]
        question_id: Option<String>,
        /// Stable request key for retries.
        #[arg(long)]
        key: String,
    },
    /// Pause a specific Run of a task.
    Pause {
        id: String,
        /// Exact Run ID to pause.
        #[arg(long)]
        run: String,
        /// Stable request key for retries.
        #[arg(long)]
        key: String,
    },
    /// Resume a paused Run of a task.
    Resume {
        id: String,
        /// Exact Run ID to resume.
        #[arg(long)]
        run: String,
        /// Stable request key for retries.
        #[arg(long)]
        key: String,
    },
});
pub async fn board(args: BoardArgs, data_dir: &Path, mode: Mode) -> ClientResult<()> {
    let command = match args.action {
        BoardAction::List => Command::BoardList,
        BoardAction::Show { id } => Command::BoardShow { id },
        BoardAction::Publish { file, key, attach } => {
            let input = read_json(file)?;
            if !attach.is_empty() {
                let lang = crate::task_output::Language::terminal();
                return mode.task(
                    args.connection
                        .client(data_dir)?
                        .publish_with_attachments(&input, &key, &attach)
                        .await?,
                    Some(lang.text("Published to the board.", "已发布到任务板。")),
                );
            }
            Command::BoardPublish { input, key }
        }
        BoardAction::Attachment {
            id,
            position,
            output,
        } => {
            return mode.detail(
                "Attachment downloaded",
                args.connection
                    .client(data_dir)?
                    .download_attachment(&id, position, &output)
                    .await?,
            );
        }
        BoardAction::Cancel { id } => Command::BoardCancel { id },
        BoardAction::Status { id } => Command::BoardStatus { id },
        BoardAction::Input {
            id,
            text,
            question_id,
            key,
        } => Command::BoardInput {
            id,
            text,
            question_id,
            key,
        },
        BoardAction::Pause { id, run, key } => Command::BoardControl {
            id,
            run,
            pause: true,
            key,
        },
        BoardAction::Resume { id, run, key } => Command::BoardControl {
            id,
            run,
            pause: false,
            key,
        },
        BoardAction::Review { id, file, key } => Command::BoardReview {
            id,
            input: read_json(file)?,
            key,
        },
    };
    mode.execute(&args.connection.client(data_dir)?, command)
        .await
}
resource!(MessageArgs, MessageAction {
    /// List durable messages, optionally filtered by instance and direction.
    List {
        /// Read sequence numbers greater than this cursor.
        #[arg(long, default_value = "0", value_parser = clap::value_parser!(i64).range(0..))]
        after: i64,
        /// Maximum number of messages to return.
        #[arg(long)]
        limit: Option<usize>,
        /// Filter by Agent instance ID.
        #[arg(long)]
        instance_id: Option<String>,
        /// Filter the selected instance's inbox or outbox.
        #[arg(long, requires = "instance_id", value_parser = ["inbox", "outbox"])]
        direction: Option<String>,
    },
    /// Show one message and its delivery and consumption state.
    Show { id: String },
    /// Send a message to an Agent instance.
    Send {
        id: String,
        /// JSON message request. Use "-" to read from stdin.
        #[arg(long)]
        file: PathBuf,
        /// Stable request key for retries.
        #[arg(long)]
        key: String,
    },
    /// Discard a queued message or resolve an unknown outcome.
    Action {
        id: String,
        #[arg(value_enum)]
        action: MessageOperation,
        /// Reason for taking this action.
        #[arg(long)]
        note: String,
        /// Stable request key for retries.
        #[arg(long)]
        key: String,
    },
});
#[derive(Clone, ValueEnum)]
enum MessageOperation {
    Discard,
    Resolve,
}
pub async fn messages(args: MessageArgs, data_dir: &Path, mode: Mode) -> ClientResult<()> {
    let command = match args.action {
        MessageAction::List {
            after,
            limit,
            instance_id,
            direction,
        } => Command::MessagesList {
            after,
            limit,
            instance_id,
            direction,
        },
        MessageAction::Show { id } => Command::MessagesShow { id },
        MessageAction::Send { id, file, key } => Command::MessagesSend {
            id,
            input: read_json(file)?,
            key,
        },
        MessageAction::Action {
            id,
            action,
            note,
            key,
        } => Command::MessagesAction {
            id,
            action: match action {
                MessageOperation::Discard => "discard",
                MessageOperation::Resolve => "resolve",
            }
            .into(),
            note,
            key,
        },
    };
    mode.execute(&args.connection.client(data_dir)?, command)
        .await
}
resource!(FleetArgs, FleetAction {
    /// List Agent instance pools, including ended one-time batches.
    List,
    /// Inspect a fleet, its slots, and its operation history.
    Show { id: String },
    /// Create a fleet and return an asynchronous operation receipt.
    Create {
        /// JSON fleet plan. Use "-" to read from stdin.
        #[arg(long)]
        file: PathBuf,
        /// Stable request key for retries.
        #[arg(long)]
        key: String,
    },
    /// Change the desired number of Agent slots.
    Scale {
        id: String,
        /// Desired number of slots.
        #[arg(long)]
        count: usize,
        /// Current fleet revision as returned by fleets show.
        #[arg(long)]
        expected_revision: i64,
        /// Stable request key for retries.
        #[arg(long)]
        key: String,
    },
    /// Terminate the fleet and return an asynchronous operation receipt.
    Terminate {
        id: String,
        /// Current fleet revision as returned by fleets show.
        #[arg(long)]
        expected_revision: i64,
        /// Stable request key for retries.
        #[arg(long)]
        key: String,
    },
});
resource!(InstanceArgs, InstanceCommand {
    /// List Agent instances and their lifecycle states.
    List,
    /// Pause, resume, drain, or terminate an instance.
    Action { id: String, #[arg(value_enum)] action: InstanceAction },
    /// Read the persisted Harness session for one instance.
    Session { id: String },
});
resource!(RunArgs, RunAction {
    /// List recent Runs.
    List,
    /// Inspect a Run's state, result, and execution evidence.
    Show { id: String },
    /// Request cancellation of a queued or running Run.
    Cancel { id: String },
});
resource!(PresetArgs, PresetAction {
    /// List active Presets and versions.
    List,
    /// Publish a versioned Preset.
    Publish {
        /// JSON Preset definition. Use "-" to read from stdin.
        #[arg(long)]
        file: PathBuf,
    },
    /// Update runtime overrides for a published Preset version.
    Configure {
        name: String,
        version: String,
        /// JSON runtime configuration. Use "-" to read from stdin.
        #[arg(long)]
        file: PathBuf,
    },
    /// Retire a Preset version from routing and future instantiation.
    Retire { name: String, version: String },
});
resource!(OperationArgs, OperationAction {
    /// Read the progress and outcome of an asynchronous operation.
    Show { id: String },
});
resource!(SettingsArgs, SettingsAction {
    /// Show the local workspace or set an existing directory for the next daemon start.
    Workspace { path: Option<PathBuf> },
    /// Read the daemon scheduling and collaboration settings.
    Show,
    /// Read available models, Presets, tools, and registered ACP agents.
    Catalog,
    /// Apply a settings patch.
    Update {
        /// JSON patch. Use "-" to read from stdin.
        #[arg(long)]
        file: PathBuf,
    },
});
resource!(ModelArgs, ModelAction {
    /// List configured model services and the default.
    List,
    /// Add or update a model service.
    Save {
        /// JSON service configuration. Use "-" to read from stdin.
        #[arg(long)]
        file: PathBuf,
    },
    /// Discover model names using a service configuration.
    Discover {
        /// JSON service configuration. Use "-" to read from stdin.
        #[arg(long)]
        file: PathBuf,
    },
    /// Check a model service using the selected model.
    Test {
        /// JSON service configuration. Use "-" to read from stdin.
        #[arg(long)]
        file: PathBuf,
    },
    /// Set the default service.
    Default { id: String },
    /// Remove a model service.
    Remove { id: String },
});
resource!(DeliveryArgs, DeliveryAction {
    /// Page completed work. Use next_before for older results.
    Work {
        /// Page cursor from the previous response.
        #[arg(long)]
        before: Option<i64>,
    },
    /// Page published files. Use next_before for older results.
    Files {
        /// Page cursor from the previous response.
        #[arg(long)]
        before: Option<i64>,
    },
    /// Inspect a published artifact and its metadata.
    Show { id: String },
    /// Save the exact artifact bytes to a new local file.
    Download {
        id: String,
        /// Destination file. It must not already exist.
        #[arg(long)]
        output: PathBuf,
    },
});
#[derive(Clone, ValueEnum)]
enum InstanceAction {
    Pause,
    Resume,
    Drain,
    Terminate,
}
impl InstanceAction {
    fn name(&self) -> &'static str {
        match self {
            Self::Pause => "pause",
            Self::Resume => "resume",
            Self::Drain => "drain",
            Self::Terminate => "terminate",
        }
    }
}
pub async fn fleets(args: FleetArgs, data_dir: &Path, mode: Mode) -> ClientResult<()> {
    use FleetAction::*;
    let command = match args.action {
        List => Command::FleetsList,
        Show { id } => Command::FleetsShow { id },
        Create { file, key } => Command::FleetsCreate {
            plan: read_json(file)?,
            key,
        },
        Scale {
            id,
            count,
            expected_revision,
            key,
        } => Command::FleetsScale {
            id,
            count,
            expected_revision,
            key,
        },
        Terminate {
            id,
            expected_revision,
            key,
        } => Command::FleetsTerminate {
            id,
            expected_revision,
            key,
        },
    };
    mode.execute(&args.connection.client(data_dir)?, command)
        .await
}
pub async fn instances(args: InstanceArgs, data_dir: &Path, mode: Mode) -> ClientResult<()> {
    let command = match args.action {
        InstanceCommand::List => Command::InstancesList,
        InstanceCommand::Action { id, action } => Command::InstancesAction {
            id,
            action: action.name().into(),
        },
        InstanceCommand::Session { id } => Command::InstancesSession { id },
    };
    mode.execute(&args.connection.client(data_dir)?, command)
        .await
}
pub async fn runs(args: RunArgs, data_dir: &Path, mode: Mode) -> ClientResult<()> {
    let command = match args.action {
        RunAction::List => Command::RunsList,
        RunAction::Show { id } => Command::RunsShow { id },
        RunAction::Cancel { id } => Command::RunsCancel { id },
    };
    mode.execute(&args.connection.client(data_dir)?, command)
        .await
}
pub async fn presets(args: PresetArgs, data_dir: &Path, mode: Mode) -> ClientResult<()> {
    let command = match args.action {
        PresetAction::List => Command::PresetsList,
        PresetAction::Configure {
            name,
            version,
            file,
        } => Command::PresetsConfigure {
            name,
            version,
            configuration: read_json(file)?,
        },
        PresetAction::Retire { name, version } => Command::PresetsRetire { name, version },
        PresetAction::Publish { file } => Command::PresetsPublish {
            preset: read_json(file)?,
        },
    };
    mode.execute(&args.connection.client(data_dir)?, command)
        .await
}
pub async fn operations(args: OperationArgs, data_dir: &Path, mode: Mode) -> ClientResult<()> {
    let OperationAction::Show { id } = args.action;
    mode.execute(
        &args.connection.client(data_dir)?,
        Command::OperationsShow { id },
    )
    .await
}
pub async fn settings(args: SettingsArgs, data_dir: &Path, mode: Mode) -> ClientResult<()> {
    let command = match args.action {
        SettingsAction::Workspace { path } => {
            let root = ant3_server::workspace_setting(data_dir, path.as_deref())?;
            return mode.detail(
                "Local workspace",
                serde_json::json!({
                    "workspace_root": root, "restart_required": path.is_some()
                }),
            );
        }
        SettingsAction::Show => Command::SettingsShow,
        SettingsAction::Catalog => Command::SettingsCatalog,
        SettingsAction::Update { file } => Command::SettingsUpdate {
            patch: read_json(file)?,
        },
    };
    mode.execute(&args.connection.client(data_dir)?, command)
        .await
}

pub async fn models(args: ModelArgs, data_dir: &Path, mode: Mode) -> ClientResult<()> {
    let command = match args.action {
        ModelAction::List => Command::ModelsList,
        ModelAction::Save { file } => Command::ModelsSave {
            input: read_json(file)?,
        },
        ModelAction::Discover { file } => Command::ModelsDiscover {
            input: read_json(file)?,
        },
        ModelAction::Test { file } => Command::ModelsTest {
            input: read_json(file)?,
        },
        ModelAction::Default { id } => Command::ModelsDefault { id },
        ModelAction::Remove { id } => Command::ModelsRemove { id },
    };
    mode.execute(&args.connection.client(data_dir)?, command)
        .await
}

pub async fn deliveries(args: DeliveryArgs, data_dir: &Path, mode: Mode) -> ClientResult<()> {
    let client = args.connection.client(data_dir)?;
    let command = match args.action {
        DeliveryAction::Work { before } => Command::DeliveriesWork { before },
        DeliveryAction::Files { before } => Command::DeliveriesFiles { before },
        DeliveryAction::Show { id } => Command::ArtifactShow { id },
        DeliveryAction::Download { id, output } => {
            return mode.detail(
                "File downloaded",
                client.download_artifact(&id, &output).await?,
            );
        }
    };
    mode.execute(&client, command).await
}

fn read_file(path: PathBuf) -> ClientResult<Vec<u8>> {
    let mut bytes = Vec::new();
    let limit = CLI_INPUT_BYTES as u64 + 1;
    if path == Path::new("-") {
        io::stdin().lock().take(limit).read_to_end(&mut bytes)?;
    } else {
        std::fs::File::open(&path)
            .map_err(|error| format!("Cannot read {}: {error}", path.display()))?
            .take(limit)
            .read_to_end(&mut bytes)?;
    }
    if bytes.len() > CLI_INPUT_BYTES {
        return Err(format!("input exceeds {} bytes", CLI_INPUT_BYTES).into());
    }
    Ok(bytes)
}
fn read_json<T: DeserializeOwned>(path: PathBuf) -> ClientResult<T> {
    Ok(serde_json::from_slice(&read_file(path)?)?)
}
