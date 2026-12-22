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
    let control_store = store.clone();
    let control_models = models.clone();
    let control_stop = shutdown.clone();
    let control_gate = work_gate.clone();
    let control_acp = acp.clone();
    let control = tokio::spawn(async move {
        let _stop_worker_on_exit = control_stop.clone().drop_guard();
        let mut tick = ant3_platform::control_tick::ControlPlaneTick::default();
        loop {
            let admission = tokio::select! {
                _ = control_stop.cancelled() => break,
                admission = control_gate.read() => admission,
            };
            if control_stop.is_cancelled() {
                break;
            }
            let acp_snapshot = control_acp.snapshot();
            let acp_executors = acp_snapshot.ids().map(str::to_owned).collect::<Vec<_>>();
            let (_, active_models) = control_store.configured_models(&control_models);
            let reviewers = reviewers(&control_store, &active_models, &acp_snapshot);
            match control_store.begin_core_operation() {
                Ok(Some(core)) => {
                    if let Err(error) = tick
                        .run_once(
                            &control_store,
                            &control_models,
                            &acp_executors,
                            reviewers,
                            control_stop.clone(),
                        )
                        .await
                    {
                        eprintln!("Control-plane tick failed: {error}");
                    }
                    drop(core);
                }
                Ok(None) => {}
                Err(error) => eprintln!("Core control admission failed: {error}"),
            }
            drop(admission);
            tokio::select! {_=control_stop.cancelled()=>break,_=tokio::time::sleep(Duration::from_millis(300))=>{}}
        }
    });
    loop {
        if shutdown.is_cancelled() || control.is_finished() {
            break;
        }
        {
            let tokens = cancellations.lock().await;
            for (run, token) in tokens.iter() {
                if store.run_should_stop(run).unwrap_or(true) {
                    token.cancel();
                }
            }
        }
        let (_, active_models) = store.configured_models(&models);
        let executors = acp.snapshot();
        if tasks.len() < ant3_platform::limits::WORKERS {
            let claim = {
                let admission = tokio::select! {
                    _ = shutdown.cancelled() => break,
                    admission = work_gate.read() => admission,
                };
                if shutdown.is_cancelled() || control.is_finished() {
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
    if let Err(error) = control.await {
        eprintln!("Control-plane tick failed: {error}");
    }
    while let Some(result) = tasks.join_next().await {
        if let Err(error) = result {
            eprintln!("Worker failed: {error}");
        }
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
