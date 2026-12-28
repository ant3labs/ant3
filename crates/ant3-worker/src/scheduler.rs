use super::runner::execute;
use super::*;
use ant3_plugin_api::lease::{ClaimedRun, RunLease};
use ant3_plugin_api::runtime::WorkGate;

const RUN_LEASE_DURATION: Duration = Duration::from_secs(30);
const RUN_LEASE_HEARTBEAT: Duration = Duration::from_secs(5);
pub const LEARNING_CONCURRENCY: usize = 1;

fn new_id() -> String {
    uuid::Uuid::new_v4().simple().to_string()
}
// A synchronous tool or a saturated async executor must not starve its own
// heartbeat. Dropping the sender on completion, panic or abort stops renewal.
// Ownership tokens and expiration remain enforced by the database.
fn heartbeat(
    store: Host,
    lease: RunLease,
    cancel: CancellationToken,
    period: Duration,
    ttl: Duration,
) -> std::io::Result<std::sync::mpsc::Sender<()>> {
    let (stop, receiver) = std::sync::mpsc::channel();
    std::thread::Builder::new()
        .name("ant3-lease".into())
        .spawn(move || {
            while let Err(std::sync::mpsc::RecvTimeoutError::Timeout) =
                receiver.recv_timeout(period)
            {
                if let Err(error) = store.renew_run_lease(&lease, ttl) {
                    if receiver
                        .try_recv()
                        .is_err_and(|e| e == std::sync::mpsc::TryRecvError::Disconnected)
                    {
                        return;
                    }
                    let _ = store.record(
                        "run.lease_renewal_failed",
                        &lease.run_id,
                        json!({
                            "error": error.1,
                            "generation": lease.generation,
                            "worker_id": lease.worker_id,
                        }),
                    );
                    eprintln!("run {}: cannot renew lease: {error}", lease.run_id);
                    if error.1 == "run_lease_lost" {
                        cancel.cancel();
                        return;
                    }
                }
            }
        })?;
    Ok(stop)
}

struct WorkerServices {
    acp: AcpSource,
    work_gate: WorkGate,
}

pub async fn worker_loop_with_work_gate(
    store: Host,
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
    store: Host,
    models: Models,
    cancellations: Cancellations,
    shutdown: CancellationToken,
    WorkerServices { acp, work_gate }: WorkerServices,
) {
    let mut tasks = tokio::task::JoinSet::new();
    let worker_id = new_id();
    let mut last_watchdog = std::time::Instant::now();
    loop {
        if shutdown.is_cancelled() {
            break;
        }
        if last_watchdog.elapsed() >= Duration::from_secs(2) {
            if let Ok(settings) = store.execution_settings() {
                let seconds = settings.budgets.no_progress_seconds;
                if seconds > 0 {
                    let _ = store.check_stalled_runs(seconds.saturating_mul(1000));
                }
            }
            last_watchdog = std::time::Instant::now();
        }
        {
            let tokens = cancellations.lock().await;
            for (run, token) in tokens.iter() {
                if store.run_should_stop(run).unwrap_or(true) {
                    token.cancel();
                }
            }
        }
        let executors = acp.snapshot();
        let capacity = store
            .max_concurrent_runs()
            .unwrap_or(ant3_plugin_api::model::DEFAULT_EXECUTION_SLOTS);
        if tasks.len() < capacity {
            let claim = {
                let admission = tokio::select! {
                    _ = shutdown.cancelled() => break,
                    admission = work_gate.read() => admission,
                };
                if shutdown.is_cancelled() {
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
                    cancellations
                        .lock()
                        .await
                        .insert(run.clone(), cancel.clone());
                    let store = store.clone();
                    let cancellations = cancellations.clone();
                    let models = models.clone();
                    tasks.spawn(async move {
                        let mut learning = None;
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
                                match heartbeat(
                                    store.clone(),
                                    lease.clone(),
                                    cancel.clone(),
                                    RUN_LEASE_HEARTBEAT,
                                    RUN_LEASE_DURATION,
                                ) {
                                    Ok(_guard) => {
                                        let (_, active_models) = execution_store.configured_models(&models);
                                        execute(
                                            &execution_store,
                                            &active_models,
                                            &payload,
                                            cancel.clone(),
                                            &executors,
                                            &mut learning,
                                        )
                                        .await
                                    }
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
                        match store.finish_run_lease(&lease, state, report) {
                            Ok(true) if let Some(job) = learning => {
                                match store.queue_memory_learning(job) {
                                    Ok(true) => {}
                                    Ok(false) => {
                                        let _ = store.record(
                                            "memory.extracted",
                                            &run,
                                            json!({"skipped":"busy"}),
                                        );
                                    }
                                    Err(error) => {
                                        let _ = store.record(
                                            "memory.extracted",
                                            &run,
                                            json!({"error":error.1}),
                                        );
                                    }
                                }
                            }
                            Ok(_) => {}
                            Err(error) => eprintln!("Cannot settle {run}: {error}"),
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
    while let Some(result) = tasks.join_next().await {
        if let Err(error) = result {
            eprintln!("Worker failed: {error}");
        }
    }
}
