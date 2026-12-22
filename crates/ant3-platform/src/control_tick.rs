//! Control-plane reconciliation driven by the daemon runtime.
//!
//! Worker starts this service, but the control-plane decisions belong to
//! Platform. Worker remains responsible for claiming and executing Runs.

use crate::{audit::Reviewers, routing::Router, store::Store};
use ant3::CancellationToken;
use ant3_models::Models;
use ant3_storage::error::PResult;

#[derive(Default)]
pub struct ControlPlaneTick {
    router: Option<(u64, Router)>,
}

impl ControlPlaneTick {
    pub async fn run_once(
        &mut self,
        store: &Store,
        models: &Models,
        acp_executors: &[String],
        reviewers: Reviewers,
        cancel: CancellationToken,
    ) -> PResult<()> {
        store.recover_expired_run_leases()?;
        store.reconcile_fleets()?;
        store.reconcile_messages()?;
        store.reconcile_board_with_reviewers(reviewers)?;
        store.core_status()?;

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
                Router::from_env(&active_models)?.with_acp_executors(
                    acp_executors.iter().map(String::as_str),
                ),
            ));
        }
        if let Some((_, router)) = &self.router {
            router.dispatch_roots(store, &active_models)?;
            router
                .route_pending(store, &active_models, cancel)
                .await?;
        }
        Ok(())
    }
}
