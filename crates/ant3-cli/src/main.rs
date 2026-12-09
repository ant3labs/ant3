use clap::{Parser, Subcommand};
use std::{net::SocketAddr, path::PathBuf};
mod commands;
mod install;
mod sharing;
use commands as cli;

#[derive(Parser)]
#[command(name = "ant3", about = "Ant³ local kernel control plane")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}
#[derive(Subcommand)]
enum Command {
    /// Publish and inspect shared tasks; the control plane selects Presets dynamically.
    Board(cli::BoardArgs),
    Messages(cli::MessageArgs),
    /// Manage durable fleets and asynchronous operation receipts.
    Fleets(cli::FleetArgs),
    /// Inspect instances, manage lifecycle, and read durable sessions.
    Instances(cli::InstanceArgs),
    /// Inspect execution evidence or cancel a Run.
    Runs(cli::RunArgs),
    /// List or publish immutable mother-agent Presets from JSON.
    Presets(cli::PresetArgs),
    /// Manage prompt bundles and opt-in local process Tool packages.
    Plugins(cli::PluginArgs),
    /// Inspect asynchronous operation completion.
    Operations(cli::OperationArgs),
    /// Inspect bounded state through the authenticated HTTP API.
    Snapshot(cli::Connection),
    /// Read up to 200 persisted events after a sequence cursor.
    Events {
        #[command(flatten)]
        connection: cli::Connection,
        #[arg(long, default_value = "0")]
        after: u64,
    },
    /// Serve outward MCP over newline-delimited stdio; read-only by default.
    Mcp {
        #[command(subcommand)]
        command: McpCommand,
    },
    /// Verify the built-in Harness and install the Linux server binary.
    Install {
        /// Install the binary in this directory. Defaults to ~/.local/bin.
        #[arg(long, value_name = "DIR")]
        bin_dir: Option<PathBuf>,
    },
    /// Start the local daemon, persistent workers and embedded Web console.
    Up {
        #[arg(long, default_value = "7333")]
        port: u16,
        #[arg(long, default_value = ".ant3")]
        data_dir: PathBuf,
        #[arg(long)]
        codex_config_dir: Option<PathBuf>,
        #[arg(long, default_value = "gpt-6-luna")]
        model: String,
        /// Allow explicitly installed local process plugins to execute as this OS user.
        #[arg(long)]
        allow_process_plugins: bool,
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
    /// Check daemon health, or run the built-in Harness locally with --harness.
    Doctor {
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
enum McpCommand {
    Serve {
        #[command(flatten)]
        connection: cli::Connection,
        /// Expose state-changing tools to this MCP client using the local operator token.
        #[arg(long)]
        allow_write: bool,
        #[arg(long, default_value = "stdio", value_parser = ["stdio"])]
        transport: String,
    },
}
#[tokio::main]
async fn main() -> ant3_client::ClientResult<()> {
    let mut args = std::env::args_os().skip(1);
    if args.next().as_deref() == Some(std::ffi::OsStr::new(ant3_server::COLONY_ENVIRONMENT_MCP_FLAG)) {
        let url = args.next().and_then(|url| url.into_string().ok()).ok_or("missing MCP URL")?;
        return ant3_server::colony_environment_mcp(&url).await;
    }
    match Cli::parse().command {
        Command::Board(args) => cli::board(args).await?,
        Command::Messages(args) => cli::messages(args).await?,
        Command::Fleets(args) => cli::fleets(args).await?,
        Command::Instances(args) => cli::instances(args).await?,
        Command::Runs(args) => cli::runs(args).await?,
        Command::Presets(args) => cli::presets(args).await?,
        Command::Plugins(args) => cli::plugins(args).await?,
        Command::Operations(args) => cli::operations(args).await?,
        Command::Snapshot(connection) => cli::print(
            connection
                .client()?
                .execute(ant3_client::Command::Snapshot)
                .await?,
        )?,
        Command::Events { connection, after } => cli::print(
            connection
                .client()?
                .execute(ant3_client::Command::EventsList { after })
                .await?,
        )?,
        Command::Mcp {
            command:
                McpCommand::Serve {
                    connection,
                    allow_write,
                    ..
                },
        } => {
            ant3_server::mcp::McpServer::new(connection.client()?, allow_write)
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
                let response = reqwest::get(format!("http://127.0.0.1:{port}/health")).await?;
                println!("{}", response.error_for_status()?.text().await?);
            }
        }
        Command::Install { bin_dir } => install::run(bin_dir.as_deref()).await?,
        Command::Share(args) => sharing::run(args)?,
        Command::Up {
            port,
            data_dir,
            codex_config_dir,
            model,
            allow_process_plugins,
            acp_executors,
            share_bind,
            share_relay,
            share_route,
        } => {
            ant3_server::up_with_sharing(
                ant3_server::Options {
                    port,
                    data_dir,
                    codex_config_dir,
                    model,
                    allow_process_plugins,
                    acp_executors,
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
