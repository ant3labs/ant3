use crate::api::{App, router};
use crate::desktop_acp;
use ant3::CancellationToken;
use ant3_domain::Protocol;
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
use tokio::{
    sync::{Mutex, OwnedRwLockWriteGuard},
    task::JoinHandle,
};
#[derive(Clone)]
pub struct Options {
    pub port: u16,
    pub data_dir: PathBuf,
    pub codex_config_dir: Option<PathBuf>,
    pub model: String,
    pub allow_process_plugins: bool,
    pub acp_executors: Option<PathBuf>,
    /// An embedded desktop may keep imports in a separate local database.
    pub imported_history_db: Option<PathBuf>,
}
pub struct Daemon {
    pub port: u16,
    task: JoinHandle<crate::ServerResult<()>>,
    store: Store,
    work_gate: runtime::WorkGate,
}

impl Daemon {
    /// Prevent new routing and claims while the host applies an idle change.
    pub async fn reserve_idle(&self) -> crate::ServerResult<Option<OwnedRwLockWriteGuard<()>>> {
        let Ok(guard) = tokio::time::timeout(
            std::time::Duration::from_millis(150),
            self.work_gate.clone().write_owned(),
        )
        .await
        else {
            return Ok(None);
        };
        let active = self.store.transaction(|tx| {
            Ok(tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM runs WHERE state IN ('queued', 'running'))",
                [],
                |row| row.get::<_, bool>(0),
            )?)
        })?;
        Ok((!active).then_some(guard))
    }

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
        "Ant³ API: http://127.0.0.1:{port}/api/v1\nData: {}\nAPI token file: {}\nWorker slots: {} · instance quota: {}\nRun ant3 debug --help for diagnostics. Configure model providers with environment variables or register external agents with --acp-executors FILE. Ctrl-C drains active runs.",
        data_dir.display(),
        data_dir.join("token").display(),
        ant3_domain::limits::WORKERS,
        ant3_domain::limits::INSTANCES,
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
    start_with_desktop_preferences(options, stop, None).await
}

pub async fn start_with_desktop_preferences(
    options: Options,
    stop: impl Future<Output = ()> + Send + 'static,
    preferences_db: Option<PathBuf>,
) -> crate::ServerResult<Daemon> {
    let Options {
        port,
        data_dir,
        codex_config_dir,
        model,
        allow_process_plugins,
        acp_executors,
        imported_history_db,
    } = options;
    let listener = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, port)).await?;
    let port = listener.local_addr()?.port();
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
    let database = ant3_storage::database::prepare_for_daemon(&data_dir)?;
    let mut store = Store::open(&database)?;
    let acp = match acp_executors {
        Some(path) => runtime::AcpExecutors::load(&path)?.into(),
        None => desktop_acp::source(preferences_db.as_deref().unwrap_or(&database))?,
    };
    if let Some(path) = imported_history_db {
        store.set_imported_history_path(path);
    }
    if data_dir.join("sharing.sqlite").try_exists()? {
        ant3_link::AccessStore::open(&data_dir)?;
    }
    store.set_workspace_root(&data_dir.join("workspaces"))?;
    if let Some(path) = std::env::var_os("ANT3_SHELL_CWD") {
        let path = PathBuf::from(path);
        if !path.is_absolute() {
            return Err("ANT3_SHELL_CWD must be an absolute directory".into());
        }
        let cwd = path
            .canonicalize()
            .map_err(|error| format!("cannot resolve ANT3_SHELL_CWD {}: {error}", path.display()))?;
        if !cwd.is_dir() {
            return Err(format!("ANT3_SHELL_CWD {} is not a directory", cwd.display()).into());
        }
        store.set_shell_cwd(cwd);
    }
    let mut models = Models::from_env();
    if let Some(root) = codex_config_dir {
        models.load_codex_responses(&root, &model)?;
    }
    let (_, configured_models) = store.configured_models(&models);
    let protocol = if configured_models.responses.is_some() {
        Protocol::OpenaiResponses
    } else if configured_models.compatible.is_some() {
        Protocol::OpenaiCompatible
    } else if configured_models.anthropic.is_some() {
        Protocol::Anthropic
    } else {
        Protocol::OpenaiResponses
    };
    store.seed_builtin_presets(&protocol)?;
    // Reject incomplete classifier configuration before accepting work.
    ant3_platform::routing::Router::from_env(&models)?;
    let plugins = if allow_process_plugins {
        ant3_plugins::ProcessHost::enabled(store.clone(), data_dir.join("plugins"))?
    } else {
        ant3_plugins::ProcessHost::disabled(store.clone())
    };
    runtime::recover_with_models(&store, &configured_models).await?;
    let cancellations = Arc::new(Mutex::new(HashMap::new()));
    let shutdown = CancellationToken::new();
    store.recover_colony_scans()?;
    store.record(
        "platform.started",
        "daemon",
        serde_json::json!({"version":env!("CARGO_PKG_VERSION")}),
    )?;
    let work_gate = runtime::WorkGate::default();
    let indexer = tokio::spawn(ant3_platform::colony_environment::index_colony_folders(
        store.clone(),
        shutdown.clone(),
    ));
    let worker = tokio::spawn(runtime::worker_loop_with_work_gate(
        store.clone(),
        models.clone(),
        cancellations.clone(),
        shutdown.clone(),
        plugins.clone(),
        acp.clone(),
        work_gate.clone(),
    ));
    let app = router(App {
        store: store.clone(),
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
    let app = app.layer(axum::Extension(acp)).layer(axum::Extension(shutdown.clone()));
    let task = tokio::spawn(async move {
        let result = axum::serve(listener, app)
            .with_graceful_shutdown(signal)
            .await;
        shutdown.cancel();
        let (worker_result, indexer_result) = tokio::join!(worker, indexer);
        worker_result?;
        indexer_result?;
        result?;
        drop(lock);
        Ok(())
    });
    Ok(Daemon {
        port,
        task,
        store,
        work_gate,
    })
}
