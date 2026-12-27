//! Control-plane reconciliation driven by the daemon runtime.
//!
//! Worker starts this service, but the control-plane decisions belong to
//! Platform. Worker remains responsible for claiming and executing Runs.

use crate::core_host::roles::AntKind;
use crate::{audit::Reviewers, routing::Router, store::Store};
use ant3::CancellationToken;
use ant3_models::Models;
use ant3_storage::error::PResult;

/// Prevents control-plane routing and Worker claims while the daemon applies
/// an idle-only change. The gate belongs to the local control plane because it
/// coordinates admission, while Worker only consumes it during execution.
use ant3_plugin_api::runtime::WorkGate;

#[derive(Default)]
pub struct ControlPlaneTick {
    router: Option<(u64, Router)>,
}

impl ControlPlaneTick {
    pub fn reviewers(store: &Store, models: &Models, acp_executors: &[String]) -> Reviewers {
        Reviewers {
            soldier: reviewer_available(store, models, acp_executors, AntKind::Soldier),
            worker: reviewer_available(store, models, acp_executors, AntKind::Worker),
        }
    }

    pub async fn run_once(
        &mut self,
        store: &Store,
        models: &Models,
        acp_executors: &[String],
        reviewers: Reviewers,
        cancel: CancellationToken,
    ) -> PResult<()> {
        self.reconcile(store, reviewers)?;

        if !store.core_enabled()? {
            self.router = None;
            return Ok(());
        }

        store.release_due_board_tasks(ant3_storage::now())?;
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
            router.route_pending(store, &active_models, cancel).await?;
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
            Ok(Some(core)) => {
                if let Err(error) = tick
                    .run_once(&store, &models, &acp_executors, reviewers, shutdown.clone())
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
        tokio::select! {
            _ = shutdown.cancelled() => break,
            _ = tokio::time::sleep(std::time::Duration::from_millis(300)) => {}
        }
    }
}

/// Recover persisted control-plane state before accepting new work.
pub fn recover(store: &Store, models: &Models, acp_executors: &[String]) -> PResult<()> {
    store.recover_startup()?;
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
