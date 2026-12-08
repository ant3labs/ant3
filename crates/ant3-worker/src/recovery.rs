use super::*;
pub(super) fn core_error(error: Error) -> Fault {
    fault(500, &error.code)
}

pub async fn recover(store: &Store) -> PResult<()> {
    recover_platform(store, false).await
}

pub async fn recover_with_models(store: &Store, models: &Models) -> PResult<()> {
    recover_platform(store, models.default_provider().is_some()).await
}

async fn recover_platform(store: &Store, soldier_available: bool) -> PResult<()> {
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
    store.reconcile_fleets()?;
    store.reconcile_messages()?;
    store.reconcile_board_with_soldier(soldier_available)
}
