//! Local CLI-only control plane. A database generation identifies a single
//! foreground server, never a PID that could have been reused by another app.
use crate::Mode;
use ant3_cli::client::ClientResult;
use serde_json::json;
use std::{net::SocketAddr, path::Path, time::Duration};
use tokio::time::{Instant, sleep};

fn open(dir: &Path) -> ClientResult<ant3_storage::Database> {
    Ok(ant3_storage::Database::open(
        &ant3_storage::database::path(dir),
    )?)
}

struct Registration(ant3_storage::Database, String);
impl Registration {
    fn register(dir: &Path, port: u16) -> ClientResult<Self> {
        let db = open(dir)?;
        let generation = db.register_cli_server(port, env!("CARGO_PKG_VERSION"))?;
        Ok(Self(db, generation))
    }
}
impl Drop for Registration {
    fn drop(&mut self) {
        let _ = self.0.clear_cli_server(&self.1);
    }
}

pub async fn run(
    options: ant3_server::Options,
    binds: &[SocketAddr],
    relay: Option<&str>,
    routes: &[String],
    mode: Mode,
) -> ClientResult<()> {
    loop {
        let (tx, rx) = tokio::sync::oneshot::channel::<Registration>();
        let (result_tx, result_rx) = tokio::sync::oneshot::channel();
        let shutdown = async move {
            let Ok(reg) = rx.await else { return };
            loop {
                sleep(Duration::from_millis(500)).await;
                if let Ok(Some(action)) = reg.0.cli_server_request(&reg.1) {
                    let _ = result_tx.send((reg, action));
                    break;
                }
            }
        };
        ant3_server::up_with_sharing_until(
            options.clone(),
            binds,
            relay,
            routes,
            |startup| {
                let reg = Registration::register(&options.data_dir, startup.port())?;
                tx.send(reg).map_err(|_| "server stopped during startup")?;
                mode.write(&serde_json::to_value(startup)?, || startup.banner())
            },
            shutdown,
        )
        .await?;
        if !matches!(result_rx.await,Ok((_,action)) if action=="restart") {
            return Ok(());
        }
    }
}

fn current(db: &ant3_storage::Database) -> ClientResult<Option<(String, u16, String)>> {
    Ok(db
        .cli_server_status()?
        .map(|status| (status.generation, status.port, status.version)))
}

async fn healthy(port: u16) -> bool {
    let Ok(client) = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(2))
        .redirect(reqwest::redirect::Policy::none())
        .build()
    else {
        return false;
    };
    let Ok(response) = client
        .get(format!("http://127.0.0.1:{port}/health"))
        .send()
        .await
    else {
        return false;
    };
    response
        .json::<serde_json::Value>()
        .await
        .is_ok_and(|v| v["status"] == "ok" && v["product"] == "Ant³")
}

pub async fn control(dir: &Path, action: &str, mode: Mode) -> ClientResult<()> {
    let db = ant3_storage::database::path(dir)
        .exists()
        .then(|| open(dir))
        .transpose()?;
    let current_server = db.as_ref().map(current).transpose()?.flatten();
    let stopped = || {
        mode.detail(
            "Ant³ Server stopped",
            json!({"state":"stopped","data_dir":dir}),
        )
    };
    let Some((generation, port, version)) = current_server else {
        if action == "restart" {
            return Err("Start the server with ant3 up first".into());
        }
        return stopped();
    };
    let db = db.unwrap();
    if !healthy(port).await {
        if action == "status" {
            return stopped();
        }
        return Err("Recorded CLI server is unreachable".into());
    }
    if action == "status" {
        return mode.detail(
            "Ant³ Server running",
            json!({"state":"running","version":version,"data_dir":dir,"port":port}),
        );
    }
    if !db.request_cli_server(&generation, action)? {
        return Err("Server generation changed or a request is already pending".into());
    }
    let deadline = Instant::now() + Duration::from_secs(60);
    while Instant::now() < deadline {
        sleep(Duration::from_millis(200)).await;
        match current(&db)? {
            None if action == "stop" => return stopped(),
            Some((next, port, version))
                if next != generation && action == "restart" && healthy(port).await =>
            {
                return mode.detail(
                    "Ant³ Server restarted",
                    json!({"state":"running","port":port,"version":version}),
                );
            }
            _ => {}
        }
    }
    Err("Timed out waiting for the CLI server to drain. Check ant3 status.".into())
}
