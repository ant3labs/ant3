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
    fmt::Write as _,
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

    pub async fn stopping(&self) {
        self.shutdown.cancelled().await;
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
    up_with_sharing_until(options,binds,relay,advertised,report,std::future::pending()).await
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
            let access = ant3_link::AccessStore::open(&data_dir)?;
            let token = std::fs::read_to_string(data_dir.join("token"))?;
            ant3_link::Sharing::start(
                ant3_link::ShareOptions {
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
        worker_slots: ant3_domain::limits::WORKERS,
        instance_quota: ant3_domain::limits::INSTANCES,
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
    if !kernel.is_empty() { store.apply_kernel_options(&kernel)?; }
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
    // Migrate only while holding the data directory lock, before starting workers.
    let workspace = crate::workspace_root::prepare(&store, &data_dir)?;
    store.set_workspace_root(&workspace)?;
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
    // Reject incomplete classifier configuration before accepting work.
    ant3_platform::routing::Router::from_env(&configured_models)?;
    runtime::recover_with_executors(&store, &configured_models, &acp.snapshot()).await?;
    let cancellations = Arc::new(Mutex::new(HashMap::new()));
    let shutdown = CancellationToken::new();
    store.recover_colony_scans()?;
    store.record(
        "platform.started",
        "daemon",
        serde_json::json!({"version":env!("CARGO_PKG_VERSION")}),
    )?;
    let work_gate = runtime::WorkGate::default();
    let indexer = tokio::spawn(runtime::colony_index::index_colony_folders(
        store.clone(),
        shutdown.clone(),
    ));
    let titles = tokio::spawn(runtime::generate_board_titles(
        store.clone(),
        models.clone(),
        shutdown.clone(),
    ));
    let worker_stop = shutdown.child_token();
    let worker = tokio::spawn(runtime::worker_loop_with_work_gate(
        store.clone(),
        models.clone(),
        cancellations.clone(),
        worker_stop.clone(),
        acp.clone(),
        work_gate.clone(),
    ));
    let state = App {
        store: store.clone(),
        token,
        cancellations,
        models,
    };
    let mut app = router(state.clone());
    if let Some(group) = crate::api::workshop::start(state, shutdown.clone(), work_gate.clone())? {
        app = app.layer(axum::Extension(group));
    }
    let app = app.layer(axum::Extension(acp))
        .layer(axum::Extension(work_gate.clone()))
        .layer(axum::Extension(shutdown.clone()));
    let stopped = shutdown.clone();
    let cancel_on_exit = shutdown.clone().drop_guard();
    let task = tokio::spawn(async move {
        let _cancel_on_exit = cancel_on_exit;
        let traces = tokio::spawn(ant3_telemetry::export(trace_database));
        let server_result =
            serve_until_worker_stops(listener, app, stop, shutdown, worker_stop, worker).await;
        traces.abort();
        let (indexer_result, titles_result) = tokio::join!(indexer, titles);
        server_result?;
        titles_result?;
        indexer_result?;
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

async fn serve_until_worker_stops(
    listener: tokio::net::TcpListener,
    app: axum::Router,
    stop: impl Future<Output = ()> + Send + 'static,
    shutdown: CancellationToken,
    worker_stop: CancellationToken,
    mut worker: JoinHandle<()>,
) -> crate::ServerResult<()> {
    let stop_token = shutdown.clone();
    let signal = async move {
        tokio::select! {
            _ = stop => stop_token.cancel(),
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
            shutdown.cancel();
            worker.await?;
            return result.map_err(Into::into);
        }
    };
    let failed = !shutdown.is_cancelled();
    shutdown.cancel();
    let (server_result, worker_result) = tokio::join!(server, async {
        match worker_result {
            Some(result) => result,
            None => worker.await,
        }
    });
    worker_result?;
    server_result?;
    if failed {
        return Err("Task Worker stopped unexpectedly".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{future::pending, time::Duration};
    use tokio::sync::oneshot;

    #[tokio::test]
    async fn unexpected_worker_exit_stops_http_without_external_shutdown() {
        let listener = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let health = format!("http://{}/health", listener.local_addr().unwrap());
        let shutdown = CancellationToken::new();
        let worker_stop = shutdown.child_token();
        let (fail, failed) = oneshot::channel();
        let worker = tokio::spawn(async move { failed.await.unwrap() });
        let app = router(App {
            store: Store::memory().unwrap(),
            token: "test-token".into(),
            cancellations: Default::default(),
            models: Models::default(),
        }).layer(axum::Extension(shutdown.clone()));
        let server = tokio::spawn(serve_until_worker_stops(
            listener, app, pending(), shutdown.clone(), worker_stop, worker,
        ));
        let client = reqwest::Client::new();
        assert_eq!(client.get(&health).send().await.unwrap().status(), 200);
        fail.send(()).unwrap();
        let error = tokio::time::timeout(Duration::from_secs(2), server)
            .await.unwrap().unwrap().unwrap_err();
        assert_eq!(error.to_string(), "Task Worker stopped unexpectedly");
        assert!(shutdown.is_cancelled());
        assert!(client.get(&health).send().await.is_err());
    }
}
