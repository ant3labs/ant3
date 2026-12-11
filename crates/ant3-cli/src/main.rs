use clap::{Parser, Subcommand};
use std::{
    io::{BufRead, Read, Write},
    net::SocketAddr,
    path::PathBuf,
    process::ExitCode,
};
mod commands;
mod debug;
mod install;
mod sharing;
use commands as cli;

#[derive(Parser)]
#[command(name = "ant3", version, about = "Ant³ local kernel control plane")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}
#[derive(Subcommand)]
enum Command {
    /// Publish and inspect shared tasks; the control plane selects Presets dynamically.
    Board(cli::BoardArgs),
    /// Send and inspect durable messages for Agent instances.
    Messages(cli::MessageArgs),
    /// Manage durable fleets and asynchronous operation receipts.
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
    /// Inspect colony activity and diagnose task or runtime issues as JSON.
    Debug(debug::Args),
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
    /// Serve outward MCP over newline-delimited stdio; read-only by default.
    Mcp {
        #[command(subcommand)]
        command: McpCommand,
    },
    /// Verify the built-in Harness and install the ant3 binary on Linux or macOS.
    Install {
        /// Install the binary in this directory. Defaults to ~/.local/bin.
        #[arg(long, value_name = "DIR")]
        bin_dir: Option<PathBuf>,
    },
    /// Start the local daemon and persistent workers.
    Up {
        /// Loopback port. Use 0 to let the system choose a free port.
        #[arg(long, default_value = "7333")]
        port: u16,
        /// Runtime data directory. Defaults to ANT3_DATA_DIR, an existing .ant3, or ~/.ant3.
        #[arg(long, value_name = "DIR")]
        data_dir: Option<PathBuf>,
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
    /// Join a colony and run portable tasks on this device.
    Worker {
        /// Worker data directory. Defaults to ANT3_DATA_DIR, an existing .ant3, or ~/.ant3.
        #[arg(long, global = true, value_name = "DIR")]
        data_dir: Option<PathBuf>,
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
#[tokio::main]
async fn main() -> ExitCode {
    match run().await {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("ant3: {error}");
            ExitCode::FAILURE
        }
    }
}

async fn run() -> ant3_cli::client::ClientResult<()> {
    let mut args = std::env::args_os().skip(1);
    if args.next().as_deref()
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
    match Cli::parse().command {
        Command::Debug(args) => debug::run(args).await?,
        Command::Board(args) => cli::board(args).await?,
        Command::Messages(args) => cli::messages(args).await?,
        Command::Fleets(args) => cli::fleets(args).await?,
        Command::Instances(args) => cli::instances(args).await?,
        Command::Runs(args) => cli::runs(args).await?,
        Command::Presets(args) => cli::presets(args).await?,
        Command::Operations(args) => cli::operations(args).await?,
        Command::Settings(args) => cli::settings(args).await?,
        Command::Models(args) => cli::models(args).await?,
        Command::Deliveries(args) => cli::deliveries(args).await?,
        Command::Snapshot(connection) => cli::print(
            connection
                .client()?
                .execute(ant3_cli::client::Command::Snapshot)
                .await?,
        )?,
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
            cli::print(connection.client()?.execute(command).await?)?;
        }
        Command::Mcp {
            command:
                McpCommand::Serve {
                    connection,
                    allow_write,
                    ..
                },
        } => {
            ant3_cli::mcp::McpServer::new(connection.client()?, allow_write)
                .serve(
                    tokio::io::BufReader::new(tokio::io::stdin()),
                    tokio::io::stdout(),
                )
                .await?;
        }
        Command::Doctor {
            port,
            harness,
            workspace,
        } => {
            if harness {
                let cwd = ant3_server::check_harness(workspace.as_deref()).await?;
                println!("Built-in Harness OK.");
                if workspace.is_some() {
                    println!("Shell working directory: {}", cwd.display());
                }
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
                println!("{health}");
            }
        }
        Command::Install { bin_dir } => install::run(bin_dir.as_deref()).await?,
        Command::Share(args) => sharing::run(args)?,
        Command::Worker { data_dir, command } => {
            let data_dir = cli::data_dir(data_dir.as_deref(), false)?;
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
                    cli::print(serde_json::json!({"paired":true,"data_dir":data_dir}))?;
                }
                WorkerCommand::Run => ant3_server::remote_worker::run(&data_dir).await?,
                WorkerCommand::Status => {
                    cli::print(ant3_server::remote_worker::status(&data_dir).await?)?
                }
                WorkerCommand::Leave => {
                    ant3_server::remote_worker::leave(&data_dir).await?;
                    cli::print(serde_json::json!({"paired":false,"data_dir":data_dir}))?;
                }
            }
        }
        Command::Up {
            port,
            data_dir,
            codex_config_dir,
            model,
            acp_executors,
            share_bind,
            share_relay,
            share_route,
        } => {
            ant3_server::up_with_sharing(
                ant3_server::Options {
                    port,
                    data_dir: cli::data_dir(data_dir.as_deref(), false)?,
                    codex_config_dir,
                    model,
                    acp_executors,
                    imported_history_db: None,
                },
                &share_bind,
                share_relay.as_deref(),
                &share_route,
            )
            .await?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;

    #[test]
    fn every_public_command_has_help() {
        fn check(command: &clap::Command) {
            for child in command
                .get_subcommands()
                .filter(|child| !child.is_hide_set())
            {
                assert!(
                    child.get_about().is_some(),
                    "{} {}",
                    command.get_name(),
                    child.get_name()
                );
                check(child);
            }
        }
        let mut command = Cli::command();
        command.build();
        check(&command);
        assert_eq!(command.get_version(), Some(env!("CARGO_PKG_VERSION")));
    }
}
