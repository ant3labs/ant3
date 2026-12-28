use crate::{commands::Connection, output::Mode};
use ant3_cli::client::{ClientResult, Command};
use clap::Subcommand;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

#[derive(clap::Args)]
pub struct Args {
    #[command(flatten)]
    connection: Connection,
    #[command(subcommand)]
    action: Action,
}

#[derive(Subcommand)]
enum Action {
    /// Create a consistent online backup through the running daemon.
    Create,
    /// List backup files under the data directory's Backups folder.
    List,
    /// Restore a backup after stopping the daemon. Current database files are kept.
    Restore {
        /// Path to a previously created backup database.
        file: PathBuf,
    },
}

pub async fn run(args: Args, data_dir: &Path, mode: Mode) -> ClientResult<()> {
    match args.action {
        Action::Create => {
            let client = args.connection.client(data_dir)?;
            let value = client.execute(Command::DiagnosticsBackup).await?;
            mode.detail("Database backup created", value)
        }
        Action::List => {
            let backups = data_dir.join("Backups");
            let mut rows: Vec<Value> = Vec::new();
            if backups.is_dir() {
                let mut entries = std::fs::read_dir(&backups)?
                    .filter_map(Result::ok)
                    .map(|entry| entry.path())
                    .filter(|path| path.extension().is_some_and(|ext| ext == "db"))
                    .collect::<Vec<_>>();
                entries.sort();
                for path in entries {
                    let bytes = std::fs::metadata(&path).map(|meta| meta.len()).unwrap_or(0);
                    rows.push(json!({
                        "file": path.file_name().and_then(|name| name.to_str()).unwrap_or_default(),
                        "path": path,
                        "bytes": bytes,
                    }));
                }
            }
            let value = json!({"backup_dir": backups, "backups": rows});
            mode.write(&value, || {
                if rows.is_empty() {
                    "No backups found.\n".into()
                } else {
                    let mut out = String::new();
                    for row in &rows {
                        out.push_str(&format!(
                            "{} · {} bytes\n",
                            row["file"].as_str().unwrap_or_default(),
                            row["bytes"].as_u64().unwrap_or_default()
                        ));
                    }
                    out
                }
            })
        }
        Action::Restore { file } => {
            let value = ant3_storage::repositories::backup::restore_backup(data_dir, &file)?;
            if value.get("workspace_warning").is_some_and(|w| !w.is_null()) {
                eprintln!("warning: backup bundle manifest not found; workspace files were not restored");
            }
            mode.detail("Database restored", value)
        }
    }
}
