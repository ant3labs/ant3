//! Control-plane reconciliation driven by the daemon runtime.
//!
//! The daemon starts this service. Platform makes routing decisions and
//! Worker claims and executes Runs.

use crate::core_host::roles::AntKind;
use crate::{
    audit::Reviewers,
    routing::{Router, RoutingDecision},
    store::Store,
};
use ant3::CancellationToken;
use ant3_models::Models;
use ant3_storage::error::PResult;

/// Prevents control-plane routing and Worker claims while the daemon applies
/// an idle-only change. The gate belongs to the local control plane because it
/// coordinates admission, while Worker only consumes it during execution.
use ant3_plugin_api::runtime::WorkGate;
use tokio::task::{JoinError, JoinSet};

pub struct ControlPlaneTick {
    router: Option<(u64, Router)>,
    decisions: JoinSet<Option<RoutingDecision>>,
    maintenance: Option<std::time::Instant>,
}

impl Default for ControlPlaneTick {
    fn default() -> Self {
        Self {
            router: None,
            decisions: JoinSet::new(),
            maintenance: None,
        }
    }
}

const MAINTENANCE_INTERVAL: std::time::Duration = std::time::Duration::from_secs(60 * 60);
const MAINTENANCE_RETRY: std::time::Duration = std::time::Duration::from_secs(5);

impl ControlPlaneTick {
    pub fn reviewers(store: &Store, models: &Models, acp_executors: &[String]) -> Reviewers {
        Reviewers {
            soldier: reviewer_available(store, models, acp_executors, AntKind::Soldier),
            worker: reviewer_available(store, models, acp_executors, AntKind::Worker),
        }
    }

    fn run_once(
        &mut self,
        store: &Store,
        models: &Models,
        acp_executors: &[String],
        reviewers: Reviewers,
        cancel: &CancellationToken,
    ) -> PResult<()> {
        self.reconcile(store, reviewers)?;
        for stalled in store.database().settle_stalled_roots(ant3_storage::now())? {
            eprintln!(
                "Board root {} marked stalled: {}",
                stalled["task_id"].as_str().unwrap_or_default(),
                stalled["title"].as_str().unwrap_or_default()
            );
        }
        if self
            .maintenance
            .is_none_or(|at| std::time::Instant::now() >= at)
        {
            let more = match store.prune_storage() {
                Ok(result) => result["more"].as_bool().unwrap_or(false),
                Err(error) => {
                    eprintln!("Storage retention maintenance failed: {error}");
                    false
                }
            };
            self.maintenance = Some(
                std::time::Instant::now()
                    + if more {
                        MAINTENANCE_RETRY
                    } else {
                        MAINTENANCE_INTERVAL
                    },
            );
        }

        if !store.core_enabled()? {
            self.router = None;
            return Ok(());
        }

        let (revision, active_models) = store.configured_models(models);
        if self
            .router
            .as_ref()
            .is_none_or(|(current, _)| *current != revision)
        {
            self.router = Some((
                revision,
                Router::from_env(&active_models)?
                    .with_acp_executors(acp_executors.iter().map(String::as_str)),
            ));
        }
        if let Some((_, router)) = &self.router {
            router.dispatch_roots(store, &active_models)?;
            router.start_pending(store, &active_models, cancel, &mut self.decisions)?;
        }
        Ok(())
    }

    pub fn reconcile(&self, store: &Store, reviewers: Reviewers) -> PResult<()> {
        store.recover_expired_run_leases()?;
        store.reconcile_fleets()?;
        store.reconcile_messages()?;
        store.reconcile_board_with_reviewers(reviewers)?;
        store.core_status()?;
        Ok(())
    }
}

fn finish_route(
    store: &Store,
    shutdown: &CancellationToken,
    result: Result<Option<RoutingDecision>, JoinError>,
) {
    match result {
        Ok(Some(decision)) => {
            if let Err(error) = decision.finish(store, shutdown) {
                eprintln!("Could not persist routing result: {error}");
            }
        }
        Ok(None) => {}
        Err(error) => eprintln!("Routing task failed: {error}"),
    }
}

/// Run the Platform control loop inside the daemon host.
///
/// The executor-id supplier is injected by Server because ACP is an external
/// transport concern. All scheduling and reconciliation decisions remain in
/// Platform, while Worker only handles the admitted Run.
pub async fn run<F>(
    store: Store,
    models: Models,
    shutdown: CancellationToken,
    work_gate: WorkGate,
    executor_ids: F,
) where
    F: Fn() -> Vec<String> + Send + Sync + 'static,
{
    let mut tick = ControlPlaneTick::default();
    loop {
        let admission = tokio::select! {
            _ = shutdown.cancelled() => break,
            admission = work_gate.read() => admission,
        };
        if shutdown.is_cancelled() {
            break;
        }
        while let Some(result) = tick.decisions.try_join_next() {
            finish_route(&store, &shutdown, result);
        }
        let acp_enabled = store
            .builtin_plugin_states()
            .ok()
            .and_then(|states| states.get("ant3-acp").copied())
            .unwrap_or(false);
        let acp_executors = if acp_enabled {
            executor_ids()
        } else {
            Vec::new()
        };
        let (_, active_models) = store.configured_models(&models);
        let reviewers = ControlPlaneTick::reviewers(&store, &active_models, &acp_executors);
        match store.begin_core_operation() {
            Ok(Some(_core)) => {
                if let Err(error) =
                    tick.run_once(&store, &models, &acp_executors, reviewers, &shutdown)
                {
                    eprintln!("Control-plane tick failed: {error}");
                }
            }
            Ok(None) => {}
            Err(error) => eprintln!("Core control admission failed: {error}"),
        }
        drop(admission);
        tokio::select! {
            _ = shutdown.cancelled() => break,
            _ = tokio::time::sleep(std::time::Duration::from_millis(300)) => {}
        }
    }
    while let Some(result) = tick.decisions.join_next().await {
        finish_route(&store, &shutdown, result);
    }
}

/// Recover persisted control-plane state before accepting new work.
pub fn recover(store: &Store, models: &Models, acp_executors: &[String]) -> PResult<()> {
    store.recover_startup()?;
    if let Err(error) = store.prune_storage() {
        eprintln!("Storage retention maintenance failed: {error}");
    }
    let reviewers = ControlPlaneTick::reviewers(store, models, acp_executors);
    ControlPlaneTick::default().reconcile(store, reviewers)
}

fn reviewer_available(
    store: &Store,
    models: &Models,
    acp_executors: &[String],
    kind: AntKind,
) -> bool {
    let (name, version) = kind.preset();
    let Ok(configuration) = store.preset_configuration(name, version) else {
        return false;
    };
    let acp_enabled = store
        .builtin_plugin_states()
        .ok()
        .and_then(|states| states.get("ant3-acp").copied())
        .unwrap_or(false);
    let harness = !acp_enabled
        && configuration.model.as_ref().map_or_else(
            || models.default_provider().is_some(),
            |choice| store.preset_model(choice).is_ok(),
        );
    (harness && !configuration.agent_only)
        || (acp_enabled
            && configuration
                .agent
                .as_ref()
                .is_some_and(|agent| acp_executors.iter().any(|id| id == &agent.executor))
            && store
                .workshop_permissions(kind)
                .is_ok_and(|rights| rights.allows_external()))
}
