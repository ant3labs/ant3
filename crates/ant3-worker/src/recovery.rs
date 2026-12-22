use super::*;
pub(super) fn core_error(error: Error) -> Fault {
    fault(500, &error.code)
}

pub async fn recover(store: &Store) -> PResult<()> {
    recover_with_models(store, &Models::from_env()).await
}

pub async fn recover_with_models(store: &Store, models: &Models) -> PResult<()> {
    recover_with_executors(store, models, &AcpExecutors::default()).await
}

pub async fn recover_with_executors(store: &Store, models: &Models, acp: &AcpExecutors) -> PResult<()> {
    recover_platform(
        store,
        ant3_platform::control_tick::ControlPlaneTick::reviewers(
            store,
            models,
            &acp.ids().map(str::to_owned).collect::<Vec<_>>(),
        ),
    )
    .await
}

async fn recover_platform(
    store: &Store,
    reviewers: ant3_platform::audit::Reviewers,
) -> PResult<()> {
    // The daemon's OS file lock proves no older platform process still owns these sessions.
    for agent in store.active_sessions()? {
        let session = store.load(&agent).await.map_err(core_error)?;
        if let Some(active) = session.active_run {
            if store.resuming_user_answer(&agent)? {
                ant3::session::recover_before_dispatch(store, &agent, &active).await
            } else {
                ant3::session::recover_interrupted(store, &agent, &active).await
            }.map_err(core_error)?;
        }
    }
    store.recover_startup()?;
    let tick = ant3_platform::control_tick::ControlPlaneTick::default();
    tick.reconcile(store, reviewers)?;
    Ok(())
}
