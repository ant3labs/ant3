use crate::{
    commands::Connection,
    output::{Mode, Table},
};
use ant3_server::gateway::AccessStore;
use ant3_server::link::Routes;
use clap::{Args, Subcommand};
use reqwest::Method;
use serde_json::json;
use std::{net::SocketAddr, path::Path};

#[derive(Args)]
pub(crate) struct ShareArgs {
    #[command(flatten)]
    connection: Connection,
    #[command(subcommand)]
    command: ShareCommand,
}

#[derive(Subcommand)]
enum ShareCommand {
    /// Show whether the daemon's sharing Gateway is running.
    Status,
    /// Start or reconfigure the daemon's sharing Gateway and save its settings.
    Start {
        /// Listener address. Repeat for multiple listeners.
        #[arg(long, required = true, value_name = "IP:PORT")]
        bind: Vec<SocketAddr>,
        /// Advertise an origin to paired devices. Repeat for alternative routes.
        #[arg(long, value_name = "ORIGIN")]
        route: Vec<String>,
        /// Maintain an SSH relay tunnel.
        #[arg(long, value_name = "SSH_URL", default_value = "")]
        relay: String,
    },
    /// Stop the Gateway and disable auto-start. Existing pairings are kept.
    Stop,
    /// Create an invitation with ordered routes to the same host.
    Invite {
        /// Ordered origin for this host. Repeat for alternative routes.
        #[arg(long = "route", required = true, value_name = "ORIGIN")]
        routes: Vec<String>,
        /// Label shown for the invitation and paired device.
        #[arg(long, default_value = "")]
        label: String,
        /// Invitation lifetime in minutes.
        #[arg(long, default_value_t = 30, value_parser = clap::value_parser!(u16).range(1..=60))]
        minutes: u16,
        /// Issue a Worker-only invitation for ant3 worker join.
        #[arg(long)]
        worker: bool,
        #[arg(long, hide = true)]
        publish: bool,
        #[arg(long, hide = true)]
        review: bool,
    },
    /// List unexpired invitations and paired devices.
    List,
    /// Revoke an invitation or a paired device.
    Revoke {
        id: String,
        /// Treat ID as a paired device ID. By default, revoke an invitation.
        #[arg(long)]
        device: bool,
    },
    /// Revoke all invitations and devices.
    RevokeAll,
}

pub(crate) async fn run(
    args: ShareArgs,
    data_dir: &Path,
    mode: Mode,
) -> ant3_server::ServerResult<()> {
    let request = match &args.command {
        ShareCommand::Status => Some((Method::GET, "/sharing/status", None)),
        ShareCommand::Start { bind, route, relay } => Some((
            Method::POST,
            "/sharing/start",
            Some(json!({"addresses":bind,"advertised":route,"relay":relay})),
        )),
        ShareCommand::Stop => Some((Method::POST, "/sharing/stop", None)),
        _ => None,
    };
    if let Some((method, path, body)) = request {
        let status = args
            .connection
            .client(data_dir)?
            .request(method, path, body, None)
            .await?;
        return mode.detail("Sharing Gateway", status);
    }

    if !data_dir.join("ant3.db").is_file()
        && !data_dir.join("platform.sqlite").is_file()
        && !data_dir.join("sharing.sqlite").is_file()
    {
        return Err(format!(
            "No runtime database in {}. Start Ant³ or pass --data-dir.",
            data_dir.display()
        )
        .into());
    }
    let access = AccessStore::open(data_dir)?;
    match args.command {
        ShareCommand::Invite {
            routes,
            label,
            minutes,
            worker,
            ..
        } => {
            let routes = Routes::new(&routes)?;
            let lifetime = i64::from(minutes) * 60;
            let invitation = if worker {
                access.create_worker_invite(&routes, &label, lifetime)?
            } else {
                access.create_invite(&routes, &label, lifetime)?
            };
            let result = serde_json::json!({
                "id": invitation.id, "url": invitation.url,
                "expires_at": invitation.expires_at, "worker": worker,
            });
            mode.write(&result, || format!("{}\n", invitation.url))?;
        }
        ShareCommand::List => mode.table(
            Table::Sharing,
            serde_json::to_value(access.access_entries()?)?,
        )?,
        ShareCommand::Revoke { id, device } => {
            if !access.remove_access(&id, device)? {
                return Err(format!(
                    "{} {id} was not found",
                    if device {
                        "Paired device"
                    } else {
                        "Invitation"
                    }
                )
                .into());
            }
            mode.detail(
                "Access revoked",
                serde_json::json!({"revoked":id,"device":device}),
            )?;
        }
        ShareCommand::Status | ShareCommand::Start { .. } | ShareCommand::Stop => unreachable!(),
        ShareCommand::RevokeAll => {
            access.revoke_all()?;
            mode.detail(
                "All sharing access revoked",
                serde_json::json!({"revoked":"all"}),
            )?;
        }
    }
    Ok(())
}
