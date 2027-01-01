use clap::{CommandFactory, Parser, Subcommand, error::ErrorKind};
use std::{
    io::{BufRead, Read, Write},
    net::SocketAddr,
    path::PathBuf,
    process::ExitCode,
};
mod backup;
mod commands;
mod debug;
mod install;
mod lifecycle;
mod output;
mod sharing;
mod task_output;
mod tool_usage;
use commands as cli;
use output::Mode;
use serde_json::json;

#[derive(Parser)]
#[command(name = "ant3", version, long_version=concat!(env!("CARGO_PKG_VERSION"), " ", env!("ANT3_TARGET"), " ", env!("ANT3_REVISION")), about = "Ant³ local kernel control plane")]
struct Cli {
    /// Print command results as JSON for this invocation.
    #[arg(long, global = true, conflicts_with = "human")]
    json: bool,
    /// Print command results for people for this invocation.
    #[arg(long, global = true, conflicts_with = "json")]
    human: bool,
    /// Use this Ant³ data directory for runtime access and output preferences.
    #[arg(long, global = true, value_name = "DIR")]
    data_dir: Option<PathBuf>,
    #[command(subcommand)]
    command: Command,
}
#[derive(Subcommand)]
enum Command {
    /// Publish and inspect shared tasks; the control plane selects Presets dynamically.
    Board(cli::BoardArgs),
    /// Talk to the persistent Workshop session and confirm collaboration plans.
    Chat(cli::ChatArgs),
    /// Manage the device-wide Ant roster.
    Ants(cli::AntArgs),
    /// Manage built-in plugins and their settings.
    Plugins(cli::PluginArgs),
    /// Send and inspect durable messages for Agent instances.
    Messages(cli::MessageArgs),
    /// Manage pools of instances that share an Agent Preset.
    Fleets(cli::FleetArgs),
    /// Inspect instances, manage lifecycle, and read durable sessions.
    Instances(cli::InstanceArgs),
    /// Inspect execution evidence or cancel a Run.
    Runs(cli::RunArgs),
    /// Manage published Agent Preset versions and runtime overrides.
    Presets(cli::PresetArgs),
    /// Inspect asynchronous operation completion.
    Operations(cli::OperationArgs),
    /// Read or update daemon settings and inspect its capability catalog.
    Settings(cli::SettingsArgs),
    /// Configure, discover, and test model services.
    Models(cli::ModelArgs),
    /// Browse completed work and retrieve delivered files.
    Deliveries(cli::DeliveryArgs),
    /// Inspect bounded state through the authenticated HTTP API.
    Snapshot(cli::Connection),
    /// Inspect colony activity and diagnose task or runtime issues.
    Debug(debug::Args),
    /// Create, list or restore consistent SQLite database backups.
    Backup(backup::Args),
    /// Read up to 200 persisted events after a sequence cursor.
    Events {
        #[command(flatten)]
        connection: cli::Connection,
        /// Read events after this sequence number.
        #[arg(long, default_value = "0", value_parser = clap::value_parser!(i64).range(0..))]
        after: i64,
        /// Read the latest 200 events.
        #[arg(long, conflicts_with = "after")]
        tail: bool,
    },
    /// Summarize native tool receipts from a local database.
    ToolUsage {
        /// Path to the existing database.
        db: PathBuf,
        /// Earliest event timestamp in Unix milliseconds.
        #[arg(long, default_value = "0", allow_hyphen_values = true)]
        since_ms: i64,
    },
    /// Show or change CLI preferences stored in ant3.db.
    Set {
        #[command(subcommand)]
        command: SetCommand,
    },
    /// Serve outward MCP over newline-delimited stdio; read-only by default.
    Mcp {
        #[command(subcommand)]
        command: McpCommand,
    },
    /// Show the standalone server registered in this data directory.
    Status,
    /// Gracefully drain and stop a standalone server.
    Stop,
    /// Restart the standalone server with its existing options.
    Restart,
    /// Upgrade this executable from a verified GitHub Release.
    Update {
        /// Use a local release archive and its trusted SHA-256 instead of GitHub.
        #[arg(long, requires = "sha256")]
        from: Option<PathBuf>,
        #[arg(long, requires = "from")]
        sha256: Option<String>,
    },
    /// Remove the installed binary, keeping the database and workspaces.
    Uninstall {
        #[arg(long, value_name = "DIR")]
        bin_dir: Option<PathBuf>,
    },
    /// Verify the built-in Harness and install ant3 for the current user.
    Install {
        /// Install the binary in this directory. Defaults to ~/.local/bin.
        #[arg(long, value_name = "DIR")]
        bin_dir: Option<PathBuf>,
    },
    /// Start the local daemon and persistent workers.
    Up {
        /// Persist a kernel tuning option before workers start. Repeat for multiple keys.
        #[arg(long, value_name = "KEY=VALUE")]
        kernel: Vec<String>,
        /// Loopback port. Use 0 to let the system choose a free port.
        #[arg(long, default_value = "7333")]
        port: u16,
        /// Read Codex provider settings from this directory.
        #[arg(long, value_name = "DIR")]
        codex_config_dir: Option<PathBuf>,
        /// Model name when using the Codex provider.
        #[arg(long, default_value = "gpt-6-luna", requires = "codex_config_dir")]
        model: String,
        /// Load local ACP executor registrations for Ant runs from a JSON file.
        #[arg(long, value_name = "FILE")]
        acp_executors: Option<PathBuf>,
        /// Listen for paired devices on a private or loopback address. Repeat for multiple interfaces.
        #[arg(long, value_name = "IP:PORT")]
        share_bind: Vec<SocketAddr>,
        /// Maintain an outbound SSH tunnel to a relay's loopback port.
        #[arg(long, value_name = "SSH_URL")]
        share_relay: Option<String>,
        /// Advertise a reachable HTTPS or SSH origin to paired devices. Repeat for multiple paths.
        #[arg(long, value_name = "ORIGIN")]
        share_route: Vec<String>,
    },
    /// Create invitations and manage paired devices.
    Share(sharing::ShareArgs),
    /// Configure trusted workshop members via JSON on stdin, or leave. Restart to apply.
    Workshop {
        #[arg(long)]
        leave: bool,
    },
    /// Join a colony and run portable tasks on this device.
    Worker {
        #[command(subcommand)]
        command: WorkerCommand,
    },
    /// Check daemon health, or run the built-in Harness locally with --harness.
    Doctor {
        /// Loopback port of the daemon to check.
        #[arg(long, default_value = "7333")]
        port: u16,
        /// Verify local commands and file tools without a daemon or model credentials.
        #[arg(long)]
        harness: bool,
        /// Directory in which to run the read-only shell check.
        #[arg(long, requires = "harness", value_name = "DIR")]
        workspace: Option<PathBuf>,
    },
}
#[derive(Subcommand)]
enum SetCommand {
    /// Show the saved output mode or switch between human and AI output.
    Mode {
        /// Save human-readable output or JSON output as the default.
        #[arg(value_enum)]
        mode: Option<Mode>,
    },
}

#[derive(Subcommand)]
enum WorkerCommand {
    /// Read a Worker invitation from stdin and save the pairing in ant3.db.
    Join {
        /// Device name visible to the colony owner.
        #[arg(long, default_value = "Worker")]
        name: String,
    },
    /// Poll the joined colony and execute portable tasks with this device's model.
    Run,
    /// Show the saved pairing and whether the colony accepts it.
    Status,
    /// Revoke this Worker's credential and remove its local pairing.
    Leave,
}
#[derive(Subcommand)]
enum McpCommand {
    /// Manage external MCP connections used by Ant³.
    Connections(cli::McpConnectionArgs),
    /// Serve MCP requests on stdin and write JSON-RPC responses to stdout.
    Serve {
        #[command(flatten)]
        connection: cli::Connection,
        /// Expose state-changing tools to this MCP client using the local operator token.
        #[arg(long)]
        allow_write: bool,
        /// MCP transport.
        #[arg(long, default_value = "stdio", value_parser = ["stdio"])]
        transport: String,
    },
}
fn main() -> ExitCode {
    if std::env::args_os().nth(1).as_deref()
        == Some(std::ffi::OsStr::new(ant3_server::DIRECTORY_HELPER_FLAG))
    {
        return report_exit(ant3_server::directory_helper());
    }
    let runtime = match tokio::runtime::Builder::new_multi_thread().enable_all().build() {
        Ok(runtime) => runtime,
        Err(error) => {
            eprintln!("ant3: {error}");
            return ExitCode::FAILURE;
        }
    };
    let result = runtime.block_on(run());
    // The command has finished or the daemon's drain deadline elapsed. Bound
    // the remaining runtime shutdown before the process supervisor restarts it.
    runtime.shutdown_timeout(std::time::Duration::from_secs(3));
    report_exit(result)
}

fn report_exit(result: ant3_cli::client::ClientResult<()>) -> ExitCode {
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("ant3: {error}");
            ExitCode::FAILURE
        }
    }
}

async fn run() -> ant3_cli::client::ClientResult<()> {
    let mut args = std::env::args_os().skip(1);
    let command = args.next();
    #[cfg(target_os = "macos")]
    if command.as_deref() == Some(std::ffi::OsStr::new(ant3_server::desktop_runtime::PROTOCOL_FLAG)) {
        if !cfg!(feature = "desktop") {
            return Err("Build ant3-cli with --features desktop".into());
        }
        println!("{}", ant3_server::desktop_runtime::PROTOCOL_VERSION);
        return Ok(());
    }
    #[cfg(target_os = "macos")]
    if command.as_deref() == Some(std::ffi::OsStr::new(ant3_server::desktop_runtime::FLAG)) {
        if !cfg!(feature = "desktop") {
            return Err("Build ant3-cli with --features desktop".into());
        }
        let spec = args
            .next()
            .and_then(|arg| arg.into_string().ok())
            .ok_or("missing desktop launch specification")?;
        let spec: ant3_server::desktop_runtime::LaunchSpec = serde_json::from_str(&spec)?;
        return ant3_server::desktop_runtime::run_managed(spec)
            .await
            .map_err(Into::into);
    }
    if command.as_deref() == Some(std::ffi::OsStr::new("--zstd-stdout")) {
        use std::io::Write as _;
        let path = args
            .next()
            .and_then(|value| value.into_string().ok())
            .ok_or("missing compressed transcript path")?;
        let file = std::fs::File::open(&path)?;
        let mut decoder = zstd::stream::read::Decoder::new(std::io::BufReader::new(file))?;
        let stdout = std::io::stdout();
        let mut output = stdout.lock();
        std::io::copy(&mut decoder, &mut output)?;
        output.flush()?;
        return Ok(());
    }
    if command.as_deref()
        == Some(std::ffi::OsStr::new(
            ant3_server::COLONY_ENVIRONMENT_MCP_FLAG,
        ))
    {
        let url = args
            .next()
            .and_then(|url| url.into_string().ok())
            .ok_or("missing MCP URL")?;
        return ant3_server::colony_environment_mcp(&url).await;
    }
    let args = Cli::parse();
    // Clap checks conflicts within a parse level. These flags also conflict across levels.
    if args.json && args.human {
        Cli::command()
            .error(
                ErrorKind::ArgumentConflict,
                "--json and --human cannot be used together",
            )
            .exit();
    }
    if let Command::ToolUsage { db, since_ms } = &args.command {
        return tool_usage::export(db, *since_ms);
    }
    let explicit_dir = args.data_dir.as_deref();
    let data_dir = cli::data_dir(explicit_dir, true)?;

    // MCP stdout carries JSON-RPC and does not depend on the CLI output preference.
    if let Command::Mcp {
        command:
            McpCommand::Serve {
                connection,
                allow_write,
                ..
            },
    } = args.command
    {
        return ant3_cli::mcp::serve(connection.client(&data_dir)?, allow_write).await;
    }

    let override_mode = if args.json {
        Some(Mode::Ai)
    } else if args.human {
        Some(Mode::Human)
    } else {
        None
    };
    if let Command::Set {
        command: SetCommand::Mode { mode },
    } = args.command
    {
        let saved = match mode {
            Some(mode) => {
                mode.save(&data_dir)?;
                mode
            }
            None => Mode::load(&data_dir)?,
        };
        return override_mode
            .unwrap_or(saved)
            .write(&json!({"mode": saved.name()}), || {
                format!("Output mode: {}\n", saved.name())
            });
    }
    let mode = match override_mode {
        Some(mode) => mode,
        None => Mode::load(&data_dir)?,
    };

    match args.command {
        Command::ToolUsage { .. } => unreachable!(),
        Command::Debug(args) => debug::run(args, &data_dir, mode).await?,
        Command::Backup(args) => backup::run(args, &data_dir, mode).await?,
        Command::Board(args) => cli::board(args, &data_dir, mode).await?,
        Command::Chat(args) => cli::chat(args, &data_dir, mode).await?,
        Command::Ants(args) => cli::ants(args, &data_dir, mode).await?,
        Command::Plugins(args) => cli::plugins(args, &data_dir, mode).await?,
        Command::Mcp {
            command: McpCommand::Connections(args),
        } => cli::mcp_connections(args, &data_dir, mode).await?,
        Command::Messages(args) => cli::messages(args, &data_dir, mode).await?,
        Command::Fleets(args) => cli::fleets(args, &data_dir, mode).await?,
        Command::Instances(args) => cli::instances(args, &data_dir, mode).await?,
        Command::Runs(args) => cli::runs(args, &data_dir, mode).await?,
        Command::Presets(args) => cli::presets(args, &data_dir, mode).await?,
        Command::Operations(args) => cli::operations(args, &data_dir, mode).await?,
        Command::Settings(args) => cli::settings(args, &data_dir, mode).await?,
        Command::Models(args) => cli::models(args, &data_dir, mode).await?,
        Command::Deliveries(args) => cli::deliveries(args, &data_dir, mode).await?,
        Command::Snapshot(connection) => {
            mode.execute(
                &connection.client(&data_dir)?,
                ant3_cli::client::Command::Snapshot,
            )
            .await?
        }
        Command::Events {
            connection,
            after,
            tail,
        } => {
            let command = if tail {
                ant3_cli::client::Command::EventsTail
            } else {
                ant3_cli::client::Command::EventsList {
                    after: after as u64,
                }
            };
            mode.execute(&connection.client(&data_dir)?, command)
                .await?;
        }
        Command::Mcp { .. } | Command::Set { .. } => unreachable!(),
        Command::Doctor {
            port,
            harness,
            workspace,
        } => {
            if harness {
                let cwd = ant3_server::check_harness(workspace.as_deref()).await?;
                mode.write(
                    &json!({"status": "ok", "harness": "built-in", "working_directory": cwd}),
                    || match workspace {
                        Some(_) => format!(
                            "Built-in Harness OK.\nShell working directory: {}\n",
                            cwd.display()
                        ),
                        None => "Built-in Harness OK.\n".into(),
                    },
                )?;
            } else {
                let response = reqwest::Client::builder()
                    .no_proxy()
                    .timeout(std::time::Duration::from_secs(3))
                    .redirect(reqwest::redirect::Policy::none())
                    .build()?
                    .get(format!("http://127.0.0.1:{port}/health"))
                    .send()
                    .await
                    .map_err(|error| format!("Cannot reach the daemon on port {port}: {error}"))?;
                let status = response.status();
                let health: serde_json::Value = response.json().await?;
                if !status.is_success() || health["status"] != "ok" || health["product"] != "Ant³"
                {
                    return Err(format!("Ant³ health check failed on port {port}: {health}").into());
                }
                mode.detail("Ant³ daemon healthy", health)?;
            }
        }
        Command::Status => {
            lifecycle::control(&cli::data_dir(explicit_dir, false)?, "status", mode).await?
        }
        Command::Stop => {
            lifecycle::control(&cli::data_dir(explicit_dir, false)?, "stop", mode).await?
        }
        Command::Restart => {
            lifecycle::control(&cli::data_dir(explicit_dir, false)?, "restart", mode).await?
        }
        Command::Update { from, sha256 } => install::update(mode, from.zip(sha256)).await?,
        Command::Uninstall { bin_dir } => install::uninstall(bin_dir.as_deref(), mode)?,
        Command::Install { bin_dir } => install::run(bin_dir.as_deref(), mode).await?,
        Command::Share(args) => sharing::run(args, &data_dir, mode).await?,
        Command::Workshop { leave } => {
            let data_dir = cli::data_dir(explicit_dir, false)?;
            let mut input = String::new();
            if !leave {
                std::io::stdin().take(65537).read_to_string(&mut input)?;
            }
            let result =
                ant3_server::configure_workshop(&data_dir, (!leave).then_some(input.as_str()))?;
            mode.detail("Restart to apply workshop membership", result)?;
        }
        Command::Worker { command } => {
            let data_dir = cli::data_dir(explicit_dir, false)?;
            match command {
                WorkerCommand::Join { name } => {
                    let mut invitation = String::new();
                    if std::io::IsTerminal::is_terminal(&std::io::stdin()) {
                        eprint!("Paste the Worker invitation and press Enter: ");
                        std::io::stderr().flush()?;
                    }
                    std::io::stdin()
                        .lock()
                        .take(8193)
                        .read_line(&mut invitation)?;
                    if invitation.trim().is_empty() {
                        return Err(
                            "Provide a Worker invitation on stdin from ant3 share invite --worker"
                                .into(),
                        );
                    }
                    ant3_server::remote_worker::join(&data_dir, invitation.trim(), name).await?;
                    mode.detail("Worker paired", json!({"paired":true,"data_dir":data_dir}))?;
                }
                WorkerCommand::Run => {
                    ant3_server::remote_worker::run_with_ready(&data_dir, || {
                        mode.write(&json!({"status": "polling", "data_dir": data_dir}), || {
                            "Worker polling for colony tasks. Press Ctrl-C to stop.\n".into()
                        })
                    })
                    .await?;
                }
                WorkerCommand::Status => mode.detail(
                    "Worker status",
                    ant3_server::remote_worker::status(&data_dir).await?,
                )?,
                WorkerCommand::Leave => {
                    ant3_server::remote_worker::leave(&data_dir).await?;
                    mode.detail(
                        "Worker unpaired",
                        json!({"paired":false,"data_dir":data_dir}),
                    )?;
                }
            }
        }
        Command::Up {
            kernel,
            port,
            codex_config_dir,
            model,
            acp_executors,
            share_bind,
            share_relay,
            share_route,
        } => {
            lifecycle::run(
                ant3_server::Options {
                    port,
                    data_dir: cli::data_dir(explicit_dir, false)?,
                    codex_config_dir,
                    model,
                    acp_executors,
                    kernel,
                },
                &share_bind,
                share_relay.as_deref(),
                &share_route,
                mode,
            )
            .await?;
        }
    }
    Ok(())
}
