use super::runner::execute;
use super::*;
use ant3_platform::scheduling::leases::{ClaimedRun, RunLease};

const RUN_LEASE_DURATION: Duration = Duration::from_secs(30);
const RUN_LEASE_HEARTBEAT: Duration = Duration::from_secs(5);
// A synchronous tool or a saturated async executor must not starve its own
// heartbeat. Dropping the sender on completion, panic or abort stops renewal.
// Ownership tokens and expiration remain enforced by the database.
fn heartbeat(
    store: Store, lease: RunLease, cancel: CancellationToken, period: Duration, ttl: Duration,
) -> std::io::Result<std::sync::mpsc::Sender<()>> {
    let (stop, receiver) = std::sync::mpsc::channel();
    std::thread::Builder::new().name("ant3-lease".into()).spawn(move || {
        while let Err(std::sync::mpsc::RecvTimeoutError::Timeout) = receiver.recv_timeout(period) {
            if let Err(error) = store.renew_run_lease(&lease, ttl) {
                if receiver.try_recv().is_err_and(|e| e == std::sync::mpsc::TryRecvError::Disconnected) {
                    return;
                }
                eprintln!("Cannot renew lease for {}: {error}", lease.run_id);
                if error.1 == "run_lease_lost" {
                    cancel.cancel();
                    return;
                }
            }
        }
    })?;
    Ok(stop)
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
    run_workers(
        store,
        models,
        cancellations,
        shutdown,
        WorkerServices {
            acp: acp.into(),
            work_gate,
        },
    )
    .await;
}

async fn run_workers(
    store: Store,
    models: Models,
    cancellations: Cancellations,
    shutdown: CancellationToken,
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
    let routing = tokio::spawn(async move {
        let _stop_worker_on_exit = route_stop.clone().drop_guard();
        let mut router:Option<(u64,ant3_platform::routing::Router)>=None;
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
            match route_store.begin_core_operation() {
                Ok(Some(_core))=>{
                    if let Err(error)=route_store.release_due_board_tasks(now()) {
                        eprintln!("Scheduled task release failed: {error}");
                    }
                    let (current,active_models)=route_store.configured_models(&route_models);
                    if router.as_ref().is_none_or(|(revision,_)| *revision!=current) {
                        match ant3_platform::routing::Router::from_env(&active_models) {
                            Ok(updated)=>router=Some((current,updated)),
                            Err(error)=>{
                                router=None;
                                eprintln!("Router configuration: {error}");
                            }
                        }
                    }
                    if let Some((_,router))=router.as_ref() {
                        let router=router.clone().with_acp_executors(route_acp.snapshot().ids());
                        if let Err(error)=router.dispatch_roots(&route_store,&active_models) {
                            eprintln!("Default task dispatch failed: {error}");
                        }
                        if let Err(error)=router.route_pending(&route_store,&active_models,route_stop.clone()).await {
                            eprintln!("Task routing failed: {error}");
                        }
                    }
                }
                Ok(None)=>router=None,
                Err(error)=>eprintln!("Core routing admission failed: {error}"),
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
            store.reconcile_board_with_reviewers(reviewers(&store, &active_models, &executors))
        {
            eprintln!("Task board reconciliation failed: {error}");
        }
        if let Err(error)=store.core_status() {
            eprintln!("Core lifecycle reconciliation failed: {error}");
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
                                match heartbeat(store.clone(), lease.clone(), cancel.clone(),
                                    RUN_LEASE_HEARTBEAT, RUN_LEASE_DURATION) {
                                    Ok(_guard) => execute(&execution_store, &models, &payload, cancel.clone(), &executors).await,
                                    Err(error) => {
                                        eprintln!("Cannot start lease renewal for {run}: {error}");
                                        Err(fault(500, "lease_renewal_unavailable"))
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
        store.reconcile_board_with_reviewers(reviewers(&store, &active_models, &acp.snapshot()))
    {
        eprintln!("Task board settlement failed: {error}");
    }
}

pub(super) fn reviewers(store: &Store, models: &Models, acp: &AcpExecutors) -> ant3_platform::audit::Reviewers {
    ant3_platform::audit::Reviewers {
        soldier: reviewer_available(store, models, acp, AntKind::Soldier),
        worker: reviewer_available(store, models, acp, AntKind::Worker),
    }
}

fn reviewer_available(store: &Store, models: &Models, acp: &AcpExecutors, kind: AntKind) -> bool {
    let (name, version) = kind.preset();
    let Ok(configuration) = store.preset_configuration(name, version) else {
        return false;
    };
    let harness = configuration.model.as_ref().map_or_else(
        || models.default_provider().is_some(),
        |choice| store.preset_model(choice).is_ok(),
    );
    (harness && !configuration.agent_only) || (configuration.agent.is_some_and(|agent| acp.contains(&agent.executor))
        && store.workshop_permissions(kind).is_ok_and(|rights| rights.allows_external()))
}
