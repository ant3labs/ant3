use super::runner::execute;
use super::*;
use ant3_platform::scheduling::leases::ClaimedRun;

const RUN_LEASE_DURATION: Duration = Duration::from_secs(30);
const RUN_LEASE_HEARTBEAT: Duration = Duration::from_secs(5);
#[cfg(feature = "test-support")]
pub async fn worker_loop(
    store: Store,
    models: Models,
    cancellations: Cancellations,
    shutdown: CancellationToken,
) {
    worker_loop_with_acp(store, models, cancellations, shutdown, AcpExecutors::default()).await;
}

#[cfg(feature = "test-support")]
pub async fn worker_loop_with_acp(
    store: Store,
    models: Models,
    cancellations: Cancellations,
    shutdown: CancellationToken,
    acp: AcpExecutors,
) {
    worker_loop_with_work_gate(
        store,
        models,
        cancellations,
        shutdown,
        acp,
        WorkGate::default(),
    )
    .await;
}

pub type WorkGate = std::sync::Arc<tokio::sync::RwLock<()>>;

struct WorkerServices {
    acp: AcpSource,
    work_gate: WorkGate,
}

pub async fn worker_loop_with_work_gate(
    store: Store,
    models: Models,
    cancellations: Cancellations,
    shutdown: CancellationToken,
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
            acp: acp.into(),
            work_gate,
        },
    )
    .await;
}

#[cfg(feature = "test-support")]
pub async fn worker_loop_with_router(
    store: Store,
    models: Models,
    cancellations: Cancellations,
    shutdown: CancellationToken,
    router: ant3_platform::routing::Router,
) {
    run_workers(
        store,
        models,
        cancellations,
        shutdown,
        (0, router),
        WorkerServices {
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
        acp,
        work_gate,
    }: WorkerServices,
) {
    let mut tasks = tokio::task::JoinSet::new();
    let worker_id = new_id();
    let route_store = store.clone();
    let route_models = models.clone();
    let route_stop = shutdown.clone();
    let route_gate = work_gate.clone();
    let route_acp = acp.clone();
    let direct = router.clone();
    let routing = tokio::spawn(async move {
        let _stop_worker_on_exit = route_stop.clone().drop_guard();
        let mut router = router;
        loop {
            let admission = tokio::select! {
                _ = route_stop.cancelled() => break,
                admission = route_gate.read() => admission,
            };
            if route_stop.is_cancelled() {
                break;
            }
            if let Err(error) = route_store.recover_expired_run_leases() {
                eprintln!("Run lease recovery failed: {error}");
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
                .route_pending(&route_store, &active_models, route_stop.clone())
                .await
            {
                eprintln!("Task routing failed: {error}");
            }
            drop(admission);
            tokio::select! {_=route_stop.cancelled()=>break,_=tokio::time::sleep(Duration::from_millis(300))=>{}}
        }
    });
    loop {
        if shutdown.is_cancelled() || routing.is_finished() {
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
                if shutdown.is_cancelled() || routing.is_finished() {
                    break;
                }
                if let Err(error) = direct.clone().with_shared_tool(executors.capability())
                    .dispatch_roots(&store, &active_models)
                {
                    eprintln!("Default task dispatch failed: {error}");
                }
                let claim = store.claim_run_lease(&worker_id, RUN_LEASE_DURATION);
                drop(admission);
                claim
            };
            match claim {
                Ok(Some(ClaimedRun { lease, payload })) => {
                    let run = lease.run_id.clone();
                    let cancel = shutdown.child_token();
                    cancellations.lock().await.insert(run.clone(), cancel.clone());
                    let store = store.clone();
                    let cancellations = cancellations.clone();
                    let models = active_models;
                    tasks.spawn(async move {
                        let outcome = match store.begin_run_dispatch(&lease) {
                            Err(error) if error.1 == "run_dispatch_cancelled" => {
                                Err(fault(409, "cancelled"))
                            }
                            Err(error) => {
                                eprintln!("Cannot dispatch {run}: {error}");
                                cancellations.lock().await.remove(&run);
                                return;
                            }
                            Ok(()) => {
                                let execution_store = store.for_execution(lease.clone());
                                let execution = execute(&execution_store, &models, &payload, cancel.clone(), &executors);
                                tokio::pin!(execution);
                                let mut heartbeat = tokio::time::interval_at(
                                    tokio::time::Instant::now() + RUN_LEASE_HEARTBEAT,
                                    RUN_LEASE_HEARTBEAT,
                                );
                                heartbeat.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
                                loop {
                                    tokio::select! {
                                        result = &mut execution => break result,
                                        _ = heartbeat.tick() => {
                                            if let Err(error) = store.renew_run_lease(&lease, RUN_LEASE_DURATION) {
                                                cancel.cancel();
                                                eprintln!("Cannot renew lease for {run}: {error}");
                                            }
                                        }
                                    }
                                }
                            }
                        };
                        let report = match outcome {
                            Ok(report) => report,
                            Err(error) => json!({"error":{"code":error.1}}),
                        };
                        let state = match report["error"]["code"].as_str() {
                            None => "completed",
                            Some("cancelled") => "cancelled",
                            Some(_) => "failed",
                        };
                        cancellations.lock().await.remove(&run);
                        if let Err(error) = store.finish_run_lease(&lease, state, report) {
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
    (harness && !configuration.agent_only) || (configuration.agent.is_some_and(|agent| acp.contains(&agent.executor))
        && store.settings_config().is_ok_and(|settings| settings.ant_permissions.soldier.allows_external()))
}
