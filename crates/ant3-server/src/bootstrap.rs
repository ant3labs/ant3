use crate::api::{App, router};
use ant3::CancellationToken;
use ant3_models::Models;
use ant3_platform::store::Store;
use ant3_worker as runtime;
use fs2::FileExt;
use std::{
    collections::HashMap,
    fs::OpenOptions,
    future::Future,
    net::{Ipv4Addr, SocketAddr},
    path::PathBuf,
    sync::Arc,
};
use tokio::{sync::Mutex, task::JoinHandle};
pub struct Options {
    pub port: u16,
    pub data_dir: PathBuf,
    pub codex_config_dir: Option<PathBuf>,
    pub model: String,
    pub allow_process_plugins: bool,
    pub acp_executors: Option<PathBuf>,
}
pub struct Daemon {
    pub port: u16,
    task: JoinHandle<crate::ServerResult<()>>,
}

impl Daemon {
    pub async fn wait(self) -> crate::ServerResult<()> {
        self.task.await?
    }
}

pub async fn up(options: Options) -> crate::ServerResult<()> {
    up_with_sharing(options, &[], None, &[]).await
}

pub async fn up_with_sharing(
    options: Options,
    binds: &[SocketAddr],
    relay: Option<&str>,
    advertised: &[String],
) -> crate::ServerResult<()> {
    if !advertised.is_empty() && binds.is_empty() {
        return Err("advertised routes require a sharing listener".into());
    }
    if relay.is_some()
        && !binds
            .iter()
            .any(|address| address.ip() == Ipv4Addr::LOCALHOST)
    {
        return Err("an outbound relay requires a 127.0.0.1 sharing listener".into());
    }
    let data_dir = options.data_dir.clone();
    let (stop, stopping) = tokio::sync::oneshot::channel();
    let daemon = start(options, async {
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = stopping => {}
        }
    })
    .await?;
    let sharing = if binds.is_empty() {
        None
    } else {
        let launch = || -> anyhow::Result<_> {
            let access = ant3_link::AccessStore::open(&data_dir)?;
            let token = std::fs::read_to_string(data_dir.join("token"))?;
            ant3_link::Gateway::start(
                binds,
                daemon.port,
                token.trim().into(),
                access,
                &tokio::runtime::Handle::current(),
            )
        };
        let launch = || -> anyhow::Result<_> {
            let mut gateway = launch()?;
            gateway.set_advertised_routes(advertised)?;
            let relay = relay
                .map(|address| {
                    let loopback = gateway
                        .addresses()
                        .iter()
                        .find(|address| address.ip() == Ipv4Addr::LOCALHOST)
                        .ok_or_else(|| anyhow::anyhow!("missing loopback sharing address"))?;
                    ant3_link::OutboundRelay::start(
                        address,
                        loopback.port(),
                        &tokio::runtime::Handle::current(),
                    )
                })
                .transpose()?;
            Ok((gateway, relay))
        };
        match launch() {
            Ok(sharing) => Some(sharing),
            Err(error) => {
                let _ = stop.send(());
                daemon.wait().await?;
                return Err(error.into());
            }
        }
    };
    let port = daemon.port;
    println!(
        "Ant³ kernel preview: http://127.0.0.1:{port}\nData: {}\nLogin / API token file: {}\nWorker slots: 8 · instance quota: 256\nOpen the console and paste the local token to log in. Ctrl-C drains active runs.",
        data_dir.display(),
        data_dir.join("token").display()
    );
    if let Some((gateway, relay)) = &sharing {
        for address in gateway.addresses() {
            println!("Sharing listener: {address}");
        }
        if relay.is_some() {
            println!("Outbound SSH relay configured");
        }
    }
    let result = daemon.wait().await;
    drop(sharing);
    drop(stop);
    result
}

/// Start the loopback API and workers, then drain them when the host signals shutdown.
/// Use port 0 to let the OS assign a free port.
pub async fn start(
    options: Options,
    stop: impl Future<Output = ()> + Send + 'static,
) -> crate::ServerResult<Daemon> {
    let Options {
        port,
        data_dir,
        codex_config_dir,
        model,
        allow_process_plugins,
        acp_executors,
    } = options;
    let listener = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, port)).await?;
    let port = listener.local_addr()?.port();
    let acp = acp_executors
        .as_deref()
        .map(runtime::AcpExecutors::load)
        .transpose()?
        .unwrap_or_default();
    std::fs::create_dir_all(&data_dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&data_dir, std::fs::Permissions::from_mode(0o700))?;
    }
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(data_dir.join("daemon.lock"))?;
    lock.try_lock_exclusive()
        .map_err(|_| "another daemon already owns this data directory")?;
    let token_path = data_dir.join("token");
    let token = match std::fs::read_to_string(&token_path) {
        Ok(token) => token.trim().to_owned(),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            use std::io::Write;
            let token = format!(
                "{}{}",
                uuid::Uuid::new_v4().simple(),
                uuid::Uuid::new_v4().simple()
            );
            let mut options = OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600);
            }
            let mut file = options.open(&token_path)?;
            file.write_all(token.as_bytes())?;
            token
        }
        Err(error) => return Err(error.into()),
    };
    if token.len() != 64 || !token.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("invalid local token file".into());
    }
    let store = Store::open(&data_dir.join("platform.sqlite"))?;
    store.set_workspace_root(&data_dir.join("workspaces"))?;
    let mut models = Models::from_env();
    if let Some(root) = codex_config_dir {
        models.load_codex_responses(&root, &model)?;
    }
    if !runtime::test_model_enabled() {
        models.local_codex = runtime::find_local_codex().await;
    }
    if !store
        .list("presets")?
        .iter()
        .any(|p| p["name"] == "default-ant" && p["version"] == "1.0.0")
    {
        let protocol = if models.responses.is_some() {
            "openai-responses"
        } else if models.compatible.is_some() {
            "openai-compatible"
        } else if models.anthropic.is_some() {
            "anthropic"
        } else {
            "openai-responses"
        };
        store.publish_definition(serde_json::json!({"name":"default-ant","version":"1.0.0","protocol":protocol,
            "purpose":"默认蚂蚁：认领并完成共享任务板中的工作。",
            "objective":"按验收条件完成任务，记录可核查的结果。",
            "instructions":"先读任务板并认领工作。使用本机工具完成任务，按需通过消息与工作区共享证据。"}))?;
    }
    // Reject incomplete classifier configuration before accepting work.
    ant3_platform::routing::Router::from_env(&models)?;
    let plugins = if allow_process_plugins {
        ant3_plugins::ProcessHost::enabled(store.clone(), data_dir.join("plugins"))?
    } else {
        ant3_plugins::ProcessHost::disabled(store.clone())
    };
    runtime::recover(&store).await?;
    let cancellations = Arc::new(Mutex::new(HashMap::new()));
    let shutdown = CancellationToken::new();
    store.record(
        "platform.started",
        "daemon",
        serde_json::json!({"version":env!("CARGO_PKG_VERSION")}),
    )?;
    let worker = tokio::spawn(runtime::worker_loop_with_acp(
        store.clone(),
        models.clone(),
        cancellations.clone(),
        shutdown.clone(),
        plugins.clone(),
        acp,
    ));
    let app = router(App {
        store,
        token,
        cancellations,
        models,
        plugins,
    });
    let stop_token = shutdown.clone();
    let signal = async move {
        stop.await;
        stop_token.cancel();
    };
    let app = app.layer(axum::Extension(shutdown.clone()));
    let task = tokio::spawn(async move {
        let result = axum::serve(listener, app)
            .with_graceful_shutdown(signal)
            .await;
        shutdown.cancel();
        worker.await?;
        result?;
        drop(lock);
        Ok(())
    });
    Ok(Daemon { port, task })
}
