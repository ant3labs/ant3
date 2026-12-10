//! Command-line execution device connected to a colony's sharing gateway.
use crate::{
    ServerResult,
    api::worker::{Assignment, OUTPUT_BYTES, Operation, Outcome},
};
use ant3::{CancellationToken, LiveOutput, Model, ModelInput};
use ant3_link::{Connector, Invitation, Routes, WORKER_PERMISSION};
use ant3_models::Models;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{path::Path, time::Duration};

#[derive(Serialize, Deserialize)]
struct Connection {
    token: String,
    host: String,
    routes: Vec<String>,
}

pub async fn join(data_dir: &Path, invitation: &str, name: String) -> ServerResult<()> {
    let invitation: Invitation = invitation.parse()?;
    let host = invitation
        .host_id
        .clone()
        .ok_or("Worker invitations require a colony identity")?;
    let (pair, _) = Connector::pair(&invitation, name).await?;
    if pair.permissions != WORKER_PERMISSION {
        return Err("Use an invitation created with ant3 share invite --worker".into());
    }
    let connection = Connection {
        token: pair.token,
        host,
        routes: invitation
            .routes
            .list()
            .iter()
            .map(|route| route.endpoint.clone())
            .collect(),
    };
    let db = ant3_storage::database::open(data_dir)?;
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS remote_worker_connection(
            id INTEGER PRIMARY KEY CHECK(id=1),
            body TEXT NOT NULL CHECK(json_valid(body))
        );",
    )?;
    db.execute(
        "INSERT INTO remote_worker_connection(id,body) VALUES(1,?)
         ON CONFLICT(id) DO UPDATE SET body=excluded.body",
        [serde_json::to_string(&connection)?],
    )?;
    Ok(())
}

pub async fn run(data_dir: &Path) -> ServerResult<()> {
    let model = Models::from_env()
        .default_provider()
        .ok_or("Configure a model provider on this execution device before running the Worker")?;
    let db = ant3_storage::database::open(data_dir)?;
    let body: String = db
        .query_row(
            "SELECT body FROM remote_worker_connection WHERE id=1",
            [],
            |row| row.get(0),
        )
        .map_err(|_| "Join a colony first with ant3 worker join")?;
    drop(db);
    let connection: Connection = serde_json::from_str(&body)?;
    let connector = Connector::new(Routes::new(&connection.routes)?, Some(connection.host))?;
    let stop = tokio::signal::ctrl_c();
    tokio::pin!(stop);
    loop {
        tokio::select! {
            result = &mut stop => return Ok(result?),
            result = rpc(&connector, &connection.token, &Operation::Claim) => {
                match result {
                    Ok(Value::Null) => {}
                    Ok(assignment) => {
                        let assignment = serde_json::from_value(assignment)?;
                        if let Err(error) = execute(&connector, &connection.token, model.as_ref(), assignment).await {
                            eprintln!("Remote Run: {error}");
                        }
                        continue;
                    }
                    Err(error) => eprintln!("Colony Worker: {error}"),
                }
            }
        }
        tokio::select! {
            result = &mut stop => return Ok(result?),
            _ = tokio::time::sleep(Duration::from_secs(1)) => {}
        }
    }
}

async fn execute(
    connector: &Connector,
    token: &str,
    model: &dyn Model,
    assignment: Assignment,
) -> ServerResult<()> {
    let Assignment {
        lease,
        task,
        instructions,
    } = assignment;
    rpc(
        connector,
        token,
        &Operation::Start {
            lease: lease.clone(),
        },
    )
    .await?;
    let _ = rpc(
        connector,
        token,
        &Operation::Progress {
            lease: lease.clone(),
            message: "已由远程设备领取，正在生成结果。".into(),
            key: "remote-started".into(),
        },
    )
    .await;
    let cancel = CancellationToken::new();
    let _cancel_on_drop = cancel.clone().drop_guard();
    let output = LiveOutput::internal();
    let result = model.complete(ModelInput {
        system: format!("{instructions}\nComplete this self-contained text task. Return your answer in text. Report missing inputs or limitations honestly."),
        text: task,
        tools: Vec::new(),
        turns: Vec::new(),
    }, &output, cancel);
    let result = tokio::time::timeout(Duration::from_secs(180), result);
    tokio::pin!(result);
    let mut heartbeat = tokio::time::interval_at(
        tokio::time::Instant::now() + Duration::from_secs(3),
        Duration::from_secs(3),
    );
    heartbeat.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let outcome = loop {
        tokio::select! {
            result = &mut result => break match result {
                Ok(Ok(reply)) if reply.calls.is_empty() && !reply.text.trim().is_empty()
                    && reply.text.len() <= OUTPUT_BYTES => Outcome::Answer { text: reply.text },
                _ => Outcome::Failed,
            },
            _ = heartbeat.tick() => {
                let status = rpc(connector, token, &Operation::Renew { lease: lease.clone() }).await?;
                if status["stop"] == true {
                    break Outcome::Cancelled;
                }
                if status["draining"] == true {
                    break Outcome::Failed;
                }
            }
        }
    };
    let finish = Operation::Finish { lease, outcome };
    for _ in 0..2 {
        if rpc(connector, token, &finish).await.is_ok() {
            return Ok(());
        }
    }
    rpc(connector, token, &finish).await?;
    Ok(())
}

async fn rpc(connector: &Connector, token: &str, operation: &Operation) -> ServerResult<Value> {
    let response = connector.worker_request(token, operation).await?;
    let status = response.status();
    if status.is_success() {
        return Ok(response.json().await?);
    }
    let body: Value = response.json().await.unwrap_or(Value::Null);
    let code = body["error"]["code"]
        .as_str()
        .unwrap_or("worker_request_failed");
    Err(format!("{code} (HTTP {status})").into())
}
