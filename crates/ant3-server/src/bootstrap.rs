use crate::api::{App, router};
use crate::desktop_acp;
use ant3_models::Models;
use ant3_models::Protocol;
use ant3_platform::store::Store;
use ant3_plugin_api::CancellationToken;
use ant3_plugin_api::runtime::WorkGate;
use fs2::FileExt;
use std::{
    collections::HashMap,
    fmt::Write as _,
    fs::OpenOptions,
    future::Future,
    net::{Ipv4Addr, SocketAddr},
    path::PathBuf,
    sync::Arc,
    time::Duration,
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
    pub acp_executors: Option<PathBuf>,
    /// An embedded desktop may keep imports in a separate local database.
    pub imported_history_db: Option<PathBuf>,
    pub kernel: Vec<String>,
}
pub struct Daemon {
    pub port: u16,
    task: JoinHandle<crate::ServerResult<()>>,
    shutdown: CancellationToken,
    store: Store,
    work_gate: WorkGate,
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
        let active = self.store.has_active_runs()? || self.store.has_active_board_routes()?;
        Ok((!active).then_some(guard))
    }

    pub async fn stopping(&self) {
        self.shutdown.cancelled().await;
    }

    pub async fn wait(mut self) -> crate::ServerResult<()> {
        tokio::select! {
            biased;
            result = &mut self.task => result?,
            _ = self.shutdown.cancelled() => {
                match tokio::time::timeout(Duration::from_secs(15), &mut self.task).await {
                    Ok(result) => result?,
                    Err(_) => Err("Daemon shutdown timed out while draining services".into()),
                }
            }
        }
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
    up_with_sharing_report(options, binds, relay, advertised, |startup| {
        print!("{}", startup.banner());
        Ok(())
    })
    .await
}

#[derive(serde::Serialize)]
pub struct Startup {
    #[serde(skip)]
    port: u16,
    api: String,
    data_dir: PathBuf,
    token_file: PathBuf,
    worker_slots: usize,
    instance_quota: usize,
    sharing_listeners: Vec<SocketAddr>,
    relay_configured: bool,
}

impl Startup {
    pub fn port(&self) -> u16 {
        self.port
    }

    pub fn banner(&self) -> String {
        let mut banner = format!(
            "Ant³ API: {}\nData: {}\nAPI token file: {}\nWorker slots: {} · instance quota: {}\n",
            self.api,
            self.data_dir.display(),
            self.token_file.display(),
            self.worker_slots,
            self.instance_quota,
        );
        for address in &self.sharing_listeners {
            let _ = writeln!(banner, "Sharing listener: {address}");
        }
        if self.relay_configured {
            banner.push_str("Outbound SSH relay configured\n");
        }
        banner.push_str("Run ant3 debug --help for diagnostics. Ctrl-C drains active runs.\n");
        banner
    }
}

pub async fn up_with_sharing_report(
    options: Options,
    binds: &[SocketAddr],
    relay: Option<&str>,
    advertised: &[String],
    report: impl FnOnce(&Startup) -> crate::ServerResult<()>,
) -> crate::ServerResult<()> {
    up_with_sharing_until(
        options,
        binds,
        relay,
        advertised,
        report,
        std::future::pending(),
    )
    .await
}

pub async fn up_with_sharing_until(
    options: Options,
    binds: &[SocketAddr],
    relay: Option<&str>,
    advertised: &[String],
    report: impl FnOnce(&Startup) -> crate::ServerResult<()>,
    shutdown: impl Future<Output = ()> + Send + 'static,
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
            _ = shutdown => {}
        }
    })
    .await?;
    let sharing = if binds.is_empty() {
        None
    } else {
        let launch = || -> anyhow::Result<_> {
            let access = crate::gateway::AccessStore::open(&data_dir)?;
            let token = std::fs::read_to_string(data_dir.join("token"))?;
            crate::gateway::Sharing::start(
                crate::gateway::ShareOptions {
                    addresses: binds,
                    advertised,
                    relay,
                    discovered: false,
                },
                daemon.port,
                token.trim().into(),
                access,
                &tokio::runtime::Handle::current(),
            )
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
    let startup = Startup {
        port: daemon.port,
        api: format!("http://127.0.0.1:{}/api/v1", daemon.port),
        token_file: data_dir.join("token"),
        data_dir,
        worker_slots: daemon.store.max_concurrent_runs()?,
        instance_quota: ant3_platform::limits::INSTANCES,
        sharing_listeners: sharing
            .as_ref()
            .map(|s| s.gateway().addresses().to_vec())
            .unwrap_or_default(),
        relay_configured: sharing.as_ref().is_some_and(|s| s.relay_configured()),
    };
    if let Err(error) = report(&startup) {
        let _ = stop.send(());
        daemon.wait().await?;
        return Err(error);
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
        acp_executors,
        imported_history_db,
        kernel,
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
    let trace_database = database.clone();
    let mut store = Store::open(&database)?;
    if !kernel.is_empty() {
        store.apply_kernel_options(&kernel)?;
    }
    let acp = match acp_executors {
        Some(path) => ant3_platform::worker_runtime::AcpExecutors::load(&path)?.into(),
        None => desktop_acp::source(preferences_db.as_deref().unwrap_or(&database))?,
    };
    if let Some(path) = imported_history_db {
        store.set_imported_history_path(path);
    }
    if data_dir.join("sharing.sqlite").try_exists()? {
        crate::gateway::AccessStore::open(&data_dir)?;
    }
    // Migrate only while holding the data directory lock, before starting workers.
    let workspace = crate::workspace_root::prepare(&store, &data_dir)?;
    store.set_workspace_root(&workspace)?;
    if let Some(path) = std::env::var_os("ANT3_SHELL_CWD") {
        let path = PathBuf::from(path);
        if !path.is_absolute() {
            return Err("ANT3_SHELL_CWD must be an absolute directory".into());
        }
        let cwd = path.canonicalize().map_err(|error| {
            format!("cannot resolve ANT3_SHELL_CWD {}: {error}", path.display())
        })?;
        if !cwd.is_dir() {
            return Err(format!("ANT3_SHELL_CWD {} is not a directory", cwd.display()).into());
        }
        store.set_shell_cwd(cwd);
    }
    let mut models = Models::from_env();
    if let Some(root) = codex_config_dir {
        models.load_codex_responses(&root, &model)?;
    }
    store.set_startup_models(&models);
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
    store.sync_builtin_plugin_domains()?;
    // Freeze the configured Store behind the Worker contract only after the
    // daemon has applied workspace and shell settings.
    let worker_host = ant3_platform::worker_runtime::Host::new(Arc::new(store.clone()));
    ant3_platform::worker_runtime::warm_mcp_connections(&store)?;
    // Reject incomplete classifier configuration before accepting work.
    if store.core_enabled()? {
        ant3_platform::routing::Router::from_env(&configured_models)?;
    }
    ant3_platform::worker_runtime::recover_sessions(&worker_host).await?;
    ant3_platform::control_tick::recover(
        &store,
        &configured_models,
        &acp.snapshot().ids().map(str::to_owned).collect::<Vec<_>>(),
    )?;
    let cancellations = Arc::new(Mutex::new(HashMap::new()));
    let shutdown = CancellationToken::new();
    store.record(
        "platform.started",
        "daemon",
        serde_json::json!({"version":env!("CARGO_PKG_VERSION")}),
    )?;
    let work_gate = WorkGate::default();
    let contributions = ant3_platform::contribution_runtime::build(&store)?;
    contributions
        .register_action(
            "ant3-telemetry",
            "telemetry.export",
            ant3_telemetry::export_handler(trace_database),
        )
        .map_err(|error| format!("telemetry contribution registration failed: {error}"))?;
    let contributions_stop = shutdown.child_token();
    let contributions_runner = contributions.clone();
    let contributions_task = tokio::spawn(async move {
        contributions_runner.run(contributions_stop).await;
    });
    let control_stop = shutdown.child_token();
    let control_acp = acp.clone();
    let control = tokio::spawn(ant3_platform::control_tick::run(
        store.clone(),
        models.clone(),
        control_stop,
        work_gate.clone(),
        move || control_acp.snapshot().ids().map(str::to_owned).collect(),
    ));
    let titles = ant3_platform::worker_runtime::spawn_title_generator(
        worker_host.clone(),
        models.clone(),
        shutdown.clone(),
    );
    let worker_stop = shutdown.child_token();
    let worker = ant3_platform::worker_runtime::spawn_worker(
        worker_host.clone(),
        models.clone(),
        cancellations.clone(),
        worker_stop.clone(),
        acp.clone(),
        work_gate.clone(),
    );
    let sharing = crate::api::sharing::SharingController::new(
        data_dir.clone(),
        port,
        token.clone(),
    );
    let shutdown_sharing = sharing.clone();
    let state = App {
        store: store.clone(),
        worker_host,
        token,
        cancellations,
        models,
        contributions,
        sharing,
    };
    let mut app = router(state.clone());
    if let Some(group) = crate::api::workshop::start(state, shutdown.clone(), work_gate.clone())? {
        app = app.layer(axum::Extension(group));
    }
    let app = app
        .layer(axum::Extension(acp))
        .layer(axum::Extension(work_gate.clone()))
        .layer(axum::Extension(shutdown.clone()));
    let stopped = shutdown.clone();
    let cancel_on_exit = shutdown.clone().drop_guard();
    let shutdown_store = store.clone();
    let shutdown_gate = work_gate.clone();
    let task = tokio::spawn(async move {
        let _cancel_on_exit = cancel_on_exit;
        let server_result = serve_until_worker_stops(
            listener,
            app,
            stop,
            shutdown,
            worker_stop,
            worker,
            ShutdownDrain {
                store: shutdown_store,
                work_gate: shutdown_gate,
            },
        )
        .await;
        eprintln!("Daemon shutdown: waiting for control plane");
        control
            .await
            .map_err(|error| -> Box<dyn std::error::Error + Send + Sync> {
                format!("Control-plane task failed: {error}").into()
            })?;
        eprintln!("Daemon shutdown: waiting for contribution runtime");
        let _ = contributions_task.await;
        shutdown_sharing.stop();
        eprintln!("Daemon shutdown: waiting for title jobs");
        server_result?;
        titles.await?;
        drop(lock);
        Ok(())
    });
    Ok(Daemon {
        port,
        task,
        shutdown: stopped,
        store,
        work_gate,
    })
}

struct ShutdownDrain {
    store: Store,
    work_gate: WorkGate,
}

async fn begin_shutdown_drain(drain: &ShutdownDrain) -> Option<OwnedRwLockWriteGuard<()>> {
    let guard = tokio::time::timeout(Duration::from_secs(5), drain.work_gate.clone().write_owned())
        .await
        .ok();
    match drain.store.drain_active_runs_for_shutdown() {
        Ok(0) => {}
        Ok(count) => eprintln!("Daemon shutdown: parking {count} active run(s)"),
        Err(error) => eprintln!("Cannot mark active runs for shutdown drain: {error}"),
    }
    guard
}

async fn serve_until_worker_stops(
    listener: tokio::net::TcpListener,
    app: axum::Router,
    stop: impl Future<Output = ()> + Send + 'static,
    shutdown: CancellationToken,
    worker_stop: CancellationToken,
    mut worker: JoinHandle<()>,
    drain: ShutdownDrain,
) -> crate::ServerResult<()> {
    let stop_token = shutdown.clone();
    let signal_drain = ShutdownDrain {
        store: drain.store.clone(),
        work_gate: drain.work_gate.clone(),
    };
    let signal = async move {
        tokio::select! {
            _ = stop => {
                let guard = begin_shutdown_drain(&signal_drain).await;
                stop_token.cancel();
                drop(guard);
            }
            _ = stop_token.cancelled() => {}
        }
    };
    let server = std::future::IntoFuture::into_future(
        axum::serve(listener, app).with_graceful_shutdown(signal),
    );
    tokio::pin!(server);
    let worker_result = tokio::select! {
        result = &mut worker => Some(result),
        _ = worker_stop.cancelled() => None,
        result = &mut server => {
            if !shutdown.is_cancelled() {
                let guard = begin_shutdown_drain(&drain).await;
                shutdown.cancel();
                drop(guard);
            } else {
                shutdown.cancel();
            }
            worker.await?;
            return result.map_err(Into::into);
        }
    };
    let failed = !shutdown.is_cancelled();
    if !shutdown.is_cancelled() {
        let guard = begin_shutdown_drain(&drain).await;
        shutdown.cancel();
        drop(guard);
    }
    eprintln!("Daemon shutdown: draining HTTP and worker");
    let (server_result, worker_result) = tokio::join!(
        tokio::time::timeout(Duration::from_secs(8), server),
        async {
            match worker_result {
                Some(result) => result,
                None => worker.await,
            }
        }
    );
    worker_result?;
    server_result.map_err(|_| "HTTP shutdown timed out")??;
    if failed {
        return Err("Task Worker stopped unexpectedly".into());
    }
    Ok(())
}
