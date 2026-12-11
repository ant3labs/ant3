use ant3_link::{AccessStore, Routes};
use clap::{Args, Subcommand};
use std::path::PathBuf;

#[derive(Args)]
pub(crate) struct ShareArgs {
    /// Runtime data directory. Defaults to ANT3_DATA_DIR or the detected local installation.
    #[arg(long, global = true, value_name = "DIR")]
    data_dir: Option<PathBuf>,
    #[command(subcommand)]
    command: ShareCommand,
}

#[derive(Subcommand)]
enum ShareCommand {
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

pub(crate) fn run(args: ShareArgs) -> ant3_server::ServerResult<()> {
    let data_dir = crate::commands::data_dir(args.data_dir.as_deref(), true)?;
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
    let access = AccessStore::open(&data_dir)?;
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
            println!("{}", invitation.url);
        }
        ShareCommand::List => println!(
            "{}",
            serde_json::to_string_pretty(&access.access_entries()?)?
        ),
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
            crate::commands::print(serde_json::json!({"revoked":id,"device":device}))?;
        }
        ShareCommand::RevokeAll => {
            access.revoke_all()?;
            crate::commands::print(serde_json::json!({"revoked":"all"}))?;
        }
    }
    Ok(())
}
