use super::runner::execute;
use super::*;
pub async fn worker_loop(
    store: Store,
    models: Models,
    cancellations: Cancellations,
    shutdown: CancellationToken,
) {
    let plugins = ant3_plugins::ProcessHost::disabled(store.clone());
    worker_loop_with_plugins(store, models, cancellations, shutdown, plugins).await
}

pub async fn worker_loop_with_plugins(
    store: Store,
    models: Models,
    cancellations: Cancellations,
    shutdown: CancellationToken,
    plugins: ant3_plugins::ProcessHost,
) {
    worker_loop_with_acp(
        store,
        models,
        cancellations,
        shutdown,
        plugins,
        AcpExecutors::default(),
    )
    .await;
}

pub async fn worker_loop_with_acp(
    store: Store,
    models: Models,
    cancellations: Cancellations,
    shutdown: CancellationToken,
    plugins: ant3_plugins::ProcessHost,
    acp: AcpExecutors,
) {
    worker_loop_with_work_gate(
        store,
        models,
        cancellations,
        shutdown,
        plugins,
        acp,
        WorkGate::default(),
    )
    .await;
}

pub type WorkGate = std::sync::Arc<tokio::sync::RwLock<()>>;

struct WorkerServices {
    plugins: ant3_plugins::ProcessHost,
    acp: AcpSource,
    work_gate: WorkGate,
}

pub async fn worker_loop_with_work_gate(
    store: Store,
    models: Models,
    cancellations: Cancellations,
    shutdown: CancellationToken,
    plugins: ant3_plugins::ProcessHost,
    acp: impl Into<AcpSource>,
    work_gate: WorkGate,
) {
    let (revision, active_models) = store.configured_models(&models);
    let router = match ant3_platform::routing::Router::from_env(&active_models) {
        Ok(router) => router,
        Err(error) => {
            eprintln!("Task routing unavailable: {error}");
            return;
        }
    };
    run_workers(
        store,
        models,
        cancellations,
        shutdown,
        (revision, router),
        WorkerServices {
            plugins,
            acp: acp.into(),
            work_gate,
        },
    )
    .await;
}

pub async fn worker_loop_with_router(
    store: Store,
    models: Models,
    cancellations: Cancellations,
    shutdown: CancellationToken,
    plugins: ant3_plugins::ProcessHost,
    router: ant3_platform::routing::Router,
) {
    run_workers(
        store,
        models,
        cancellations,
        shutdown,
        (0, router),
        WorkerServices {
            plugins,
            acp: AcpExecutors::default().into(),
            work_gate: WorkGate::default(),
        },
    )
    .await;
}

async fn run_workers(
    store: Store,
    models: Models,
    cancellations: Cancellations,
    shutdown: CancellationToken,
    (mut revision, router): (u64, ant3_platform::routing::Router),
    WorkerServices {
        plugins,
        acp,
        work_gate,
    }: WorkerServices,
) {
    let mut tasks = tokio::task::JoinSet::new();
    let route_store = store.clone();
    let route_models = models.clone();
    let route_stop = shutdown.clone();
    let route_gate = work_gate.clone();
    let processes = plugins.is_enabled();
    let route_acp = acp.clone();
    let routing = tokio::spawn(async move {
        let mut router = router;
        loop {
            let admission = tokio::select! {
                _ = route_stop.cancelled() => break,
                admission = route_gate.read() => admission,
            };
            if route_stop.is_cancelled() {
                break;
            }
            if let Err(error) = route_store.release_due_board_tasks(now()) {
                eprintln!("Scheduled task release failed: {error}");
            }
            let (current, active_models) = route_store.configured_models(&route_models);
            if current != revision {
                match ant3_platform::routing::Router::from_env(&active_models) {
                    Ok(updated) => {
                        router = updated;
                        revision = current;
                    }
                    Err(error) => eprintln!("Router configuration: {error}"),
                }
            }
            router = router.with_shared_tool(route_acp.snapshot().capability());
            if let Err(error) = router
                .route_pending(&route_store, &active_models, processes, route_stop.clone())
                .await
            {
                eprintln!("Task routing failed: {error}");
            }
            drop(admission);
            tokio::select! {_=route_stop.cancelled()=>break,_=tokio::time::sleep(Duration::from_millis(300))=>{}}
        }
    });
    loop {
        if shutdown.is_cancelled() {
            break;
        }
        if let Err(error) = store.reconcile_fleets() {
            eprintln!("Fleet reconciliation failed: {error}");
        }
        {
            let tokens = cancellations.lock().await;
            for (run, token) in tokens.iter() {
                if store.run_should_stop(run).unwrap_or(true) {
                    token.cancel();
                }
            }
        }
        if let Err(error) = store.reconcile_messages() {
            eprintln!("Message reconciliation failed: {error}");
        }
        let (_, active_models) = store.configured_models(&models);
        let executors = acp.snapshot();
        if let Err(error) =
            store.reconcile_board_with_soldier(soldier_available(&store, &active_models, &executors))
        {
            eprintln!("Task board reconciliation failed: {error}");
        }
        if tasks.len() < ant3_platform::limits::WORKERS {
            let claim = {
                let admission = tokio::select! {
                    _ = shutdown.cancelled() => break,
                    admission = work_gate.read() => admission,
                };
                if shutdown.is_cancelled() {
                    break;
                }
                let claim = store.claim();
                drop(admission);
                claim
            };
            match claim {
                Ok(Some(work)) => {
                    let run = work["id"].as_str().unwrap_or_default().to_string();
                    let agent = work["instance_id"].as_str().unwrap_or_default().to_string();
                    let cancel = shutdown.child_token();
                    cancellations
                        .lock()
                        .await
                        .insert(run.clone(), cancel.clone());
                    let store = store.clone();
                    let cancellations = cancellations.clone();
                    let models = active_models;
                    let plugins = plugins.clone();
                    tasks.spawn(async move {
                        if store.run_should_stop(&run).unwrap_or(true) {
                            cancel.cancel();
                        }
                        let outcome = execute(&store, &models, &work, cancel, &plugins, &executors).await;
                        let report = match outcome {
                            Ok(report) => report,
                            Err(error) => json!({"error":{"code":error.1}}),
                        };
                        let state = match report["error"]["code"].as_str() {
                            None => "completed",
                            Some("cancelled") => "cancelled",
                            Some(_) => "failed",
                        };
                        let mut tokens = cancellations.lock().await;
                        tokens.remove(&run);
                        if let Err(error) = store.finish(&run, &agent, state, report) {
                            eprintln!("Cannot settle {run}: {error}");
                        }
                    });
                    continue;
                }
                Ok(None) => {}
                Err(error) => eprintln!("Queue claim failed: {error}"),
            }
        }
        tokio::select! {
            _=shutdown.cancelled()=>break,
            _=tokio::time::sleep(Duration::from_millis(150))=>{},
            _=tasks.join_next(),if !tasks.is_empty()=>{},
        }
    }
    // Cancellation is cooperative; drain all started Ant calls before releasing the lock.
    shutdown.cancel();
    if let Err(error) = routing.await {
        eprintln!("Task router failed: {error}");
    }
    while let Some(result) = tasks.join_next().await {
        if let Err(error) = result {
            eprintln!("Worker failed: {error}");
        }
    }
    let (_, active_models) = store.configured_models(&models);
    if let Err(error) =
        store.reconcile_board_with_soldier(soldier_available(&store, &active_models, &acp.snapshot()))
    {
        eprintln!("Task board settlement failed: {error}");
    }
}

fn soldier_available(store: &Store, models: &Models, acp: &AcpExecutors) -> bool {
    let (name, version) = AntKind::Soldier.preset();
    let Ok(configuration) = store.preset_configuration(name, version) else {
        return false;
    };
    let harness = configuration.model.as_ref().map_or_else(
        || models.default_provider().is_some(),
        |choice| store.preset_model(choice).is_ok(),
    );
    harness || (configuration.agent.is_some_and(|agent| acp.contains(&agent.executor))
        && store.settings_config().is_ok_and(|settings| settings.ant_permissions.soldier.allows_external()))
}
