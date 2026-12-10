use ant3_link::{AccessStore, Routes};
use clap::{Args, Subcommand};
use std::path::PathBuf;

#[derive(Args)]
pub(crate) struct ShareArgs {
    #[arg(long, default_value = ".ant3", global = true)]
    data_dir: PathBuf,
    #[command(subcommand)]
    command: ShareCommand,
}

#[derive(Subcommand)]
enum ShareCommand {
    /// Create an invitation with ordered routes to the same host.
    Invite {
        #[arg(long = "route", required = true, value_name = "ORIGIN")]
        routes: Vec<String>,
        #[arg(long, default_value = "")]
        label: String,
        #[arg(long, default_value_t = 30, value_parser = clap::value_parser!(u16).range(1..=60))]
        minutes: u16,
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
        #[arg(long)]
        device: bool,
    },
    /// Revoke all invitations and devices.
    RevokeAll,
}

pub(crate) fn run(args: ShareArgs) -> ant3_server::ServerResult<()> {
    let access = AccessStore::open(&args.data_dir)?;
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
        ShareCommand::Revoke { id, device } => access.revoke_access(&id, device)?,
        ShareCommand::RevokeAll => access.revoke_all()?,
    }
    Ok(())
}
