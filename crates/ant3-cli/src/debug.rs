use crate::{
    commands::Connection,
    output::{Mode, Table},
};
use ant3_cli::client::{ClientResult, Command, PlatformClient};
use clap::Subcommand;
use serde_json::{Value, json};
use std::path::Path;

#[derive(clap::Args)]
pub struct Args {
    #[command(flatten)]
    connection: Connection,
    #[command(subcommand)]
    view: Option<View>,
}

#[derive(Subcommand)]
enum View {
    /// Show runtime queues, leases, checkpoints and model health.
    Overview,
    /// Show pending reviews, inconclusive audits, budget exhaustion and interrupted runs.
    Inbox,
    /// Show members, Preset experience, pool budget and recent colony events.
    Colony,
    /// Show the board and diagnostics for a root task, including its energy ledger.
    Board { id: Option<String> },
    /// Show recent runs or inspect one run's report and tool receipts.
    Runs { id: Option<String> },
    /// Inspect persisted events after a sequence cursor.
    Events {
        /// Read events after this sequence number. Omit for the latest 200.
        #[arg(long, value_parser = clap::value_parser!(i64).range(0..))]
        after: Option<i64>,
    },
    /// Show instances or inspect the durable session of one instance.
    Instances { id: Option<String> },
    /// Show Agent pools or inspect the slots and operations of one pool.
    Fleets { id: Option<String> },
    /// Inspect recent message delivery records or one message.
    Messages { id: Option<String> },
    /// Inspect private instance workspaces, directories or text files.
    Workspace {
        id: Option<String>,
        /// Relative path in the instance workspace. Omit to list its root.
        #[arg(long, requires = "id")]
        path: Option<String>,
        /// Read the text file at --path.
        #[arg(long, requires_all = ["id", "path"])]
        file: bool,
    },
    /// Inspect current scheduling and energy settings.
    Settings,
    /// Inspect the implementation status recorded in this build.
    Capabilities,
}

pub async fn run(args: Args, data_dir: &Path, mode: Mode) -> ClientResult<()> {
    let client = args.connection.client(data_dir)?;
    let (table, title) = match &args.view {
        None => (None, "Runtime diagnostics"),
        Some(View::Overview) => (None, "Runtime overview"),
        Some(View::Inbox) => (None, "Items requiring attention"),
        Some(View::Colony) => (None, "Colony diagnostics"),
        Some(View::Board { id: None }) => (Some(Table::Tasks), ""),
        Some(View::Board { .. }) => (None, "Task diagnostics"),
        Some(View::Runs { id: None }) => (Some(Table::Runs), ""),
        Some(View::Runs { .. }) => (None, "Run diagnostics"),
        Some(View::Events { .. }) => (Some(Table::Events), ""),
        Some(View::Instances { id: None }) => (Some(Table::Instances), ""),
        Some(View::Instances { .. }) => (None, "Instance session"),
        Some(View::Fleets { id: None }) => (Some(Table::Fleets), ""),
        Some(View::Fleets { .. }) => (None, "Fleet diagnostics"),
        Some(View::Messages { id: None }) => (Some(Table::Messages), ""),
        Some(View::Messages { .. }) => (None, "Message diagnostics"),
        Some(View::Workspace { id: None, .. }) => (Some(Table::Workspaces), ""),
        Some(View::Workspace { file: true, .. }) => (None, "Workspace file"),
        Some(View::Workspace { .. }) => (Some(Table::WorkspaceEntries), ""),
        Some(View::Settings) => (None, "Daemon settings"),
        Some(View::Capabilities) => (None, "Capability index"),
    };
    let result = match args.view {
        None => {
            let (snapshot, diagnostics) = tokio::try_join!(
                client.execute(Command::Snapshot),
                client.execute(Command::DiagnosticsOverview),
            )?;
            json!({
                "version": snapshot["version"], "capacity": snapshot["capacity"],
                "router": snapshot["board"]["router"],
                "attention": attention(&snapshot),
                "diagnostics": diagnostics,
            })
        }
        Some(View::Overview) => client.execute(Command::DiagnosticsOverview).await?,
        Some(View::Inbox) => attention(&client.execute(Command::Snapshot).await?),
        Some(View::Colony) => colony(&client).await?,
        Some(View::Board { id: Some(id) }) => {
            let task = client.execute(Command::BoardShow { id }).await?;
            let root = task["root_id"]
                .as_str()
                .ok_or("task response omitted root_id")?
                .to_owned();
            let (energy, traces) = tokio::try_join!(
                client.execute(Command::BoardEnergy { id: root.clone() }),
                client.execute(Command::BoardTraces { root }),
            )?;
            json!({"task": task, "root_energy": energy, "root_traces": traces})
        }
        Some(View::Board { id: None }) => client.execute(Command::BoardList).await?,
        Some(View::Runs { id: Some(id) }) => client.execute(Command::RunsShow { id }).await?,
        Some(View::Runs { id: None }) => client.execute(Command::Snapshot).await?["runs"].take(),
        Some(View::Events { after }) => {
            client
                .execute(match after {
                    Some(after) => Command::EventsList {
                        after: after as u64,
                    },
                    None => Command::EventsTail,
                })
                .await?
        }
        Some(View::Instances { id: Some(id) }) => {
            client.execute(Command::InstancesSession { id }).await?
        }
        Some(View::Instances { id: None }) => client.execute(Command::InstancesList).await?,
        Some(View::Fleets { id: Some(id) }) => client.execute(Command::FleetsShow { id }).await?,
        Some(View::Fleets { id: None }) => client.execute(Command::FleetsList).await?,
        Some(View::Messages { id: Some(id) }) => {
            client.execute(Command::MessagesShow { id }).await?
        }
        Some(View::Messages { id: None }) => {
            client.execute(Command::Snapshot).await?["messages"].take()
        }
        Some(View::Workspace {
            id: Some(id),
            path: Some(path),
            file: true,
        }) => client.execute(Command::WorkspaceFile { id, path }).await?,
        Some(View::Workspace {
            id: Some(id), path, ..
        }) => {
            client
                .execute(Command::WorkspaceDirectory {
                    id,
                    path: path.unwrap_or_default(),
                })
                .await?
        }
        Some(View::Workspace { id: None, .. }) => client.execute(Command::WorkspaceCatalog).await?,
        Some(View::Settings) => client.execute(Command::SettingsShow).await?,
        Some(View::Capabilities) => client.capabilities().await?,
    };
    match table {
        Some(table) => mode.table(table, result),
        None => mode.detail(title, result),
    }
}

fn items(value: &Value) -> impl Iterator<Item = &Value> {
    value.as_array().into_iter().flatten()
}

fn attention(snapshot: &Value) -> Value {
    let mut findings = Vec::new();
    for task in items(&snapshot["board"]["tasks"]) {
        let latest_audit = items(&task["audits"]).last().unwrap_or(&Value::Null);
        let state = latest_audit["state"].as_str().unwrap_or_default();
        let reviewed_since = latest_audit["finished_at"]
            .as_i64()
            .is_some_and(|finished| {
                items(&task["reviews"]).any(|review| {
                    review["created_at"]
                        .as_i64()
                        .is_some_and(|at| at >= finished)
                })
            });
        let details =
            json!({"task_id": task["id"], "title": task["title"], "run_id": task["run_id"]});
        if task["parent_id"].is_null()
            && task["review_state"] == "pending"
            && !matches!(state, "pending" | "running")
        {
            findings.push(json!({"kind": "pending_review", "task": details}));
        }
        if matches!(state, "inconclusive" | "failed")
            && task["review_state"] != "accepted"
            && !reviewed_since
        {
            findings
                .push(json!({"kind": "audit_unresolved", "task": details, "audit": latest_audit}));
        }
        if task["state"] == "failed" && task["error"] == "energy_exhausted" {
            findings.push(
                json!({"kind": "energy_exhausted", "task": details, "energy": task["energy"]}),
            );
        }
    }
    for run in items(&snapshot["runs"]).filter(|run| run["state"] == "interrupted") {
        findings.push(json!({"kind": "outcome_unknown", "run_id": run["id"]}));
    }
    let board = &snapshot["board"];
    if board["model_configured"] == false && board["worker_external_agent"].is_null() {
        findings.push(json!({"kind": "no_worker_model_or_external_agent"}));
    }
    json!(findings)
}

async fn colony(client: &PlatformClient) -> ClientResult<Value> {
    let (snapshot, pool, experience, events) = tokio::try_join!(
        client.execute(Command::Snapshot),
        client.execute(Command::SwarmPool),
        client.execute(Command::PresetExperience),
        client.execute(Command::EventsTail),
    )?;
    let tasks = &snapshot["board"]["tasks"];
    let members: Vec<_> = items(&snapshot["instances"])
        .filter(|instance| instance["state"] != "terminated")
        .map(|instance| {
            let preset = items(&snapshot["presets"]).find(|p| {
                p["name"] == instance["preset_name"] && p["version"] == instance["preset_version"]
            });
            let task = items(tasks)
                .find(|task| task["state"] == "running" && task["instance_id"] == instance["id"]);
            json!({
                "id": instance["id"], "state": instance["state"],
                "preset": instance["preset_name"], "version": instance["preset_version"],
                "purpose": preset.map(|p| &p["definition"]["purpose"]),
                "current_task": task.map(|t| json!({"id":t["id"], "title":t["title"]})),
            })
        })
        .collect();
    let costs: Vec<_> = items(tasks)
        .filter(|task| task["parent_id"].is_null())
        .map(|task| {
            let accepted_at = items(&task["reviews"])
                .filter(|review| review["decision"] == "accepted")
                .filter_map(|review| review["created_at"].as_i64())
                .max();
            json!({
                "task_id": task["id"], "title": task["title"], "energy": task["energy"],
                "time_to_delivery_ms": accepted_at.zip(task["created_at"].as_i64())
                    .map(|(finished, created)| finished.saturating_sub(created)),
            })
        })
        .collect();
    let colony_events: Vec<_> = items(&events["events"])
        .filter(|event| {
            event["kind"]
                .as_str()
                .is_some_and(|kind| kind.starts_with("swarm.") || kind.starts_with("board."))
        })
        .collect();
    Ok(
        json!({"members": members, "pool": pool, "preset_experience": experience["experience"],
        "task_costs": costs, "events": colony_events}),
    )
}
