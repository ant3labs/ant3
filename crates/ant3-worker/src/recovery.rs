use super::*;
pub(super) fn core_error(error: Error) -> Fault {
    fault(500, &error.code)
}

pub async fn recover_sessions(store: &Host) -> PResult<()> {
    // The daemon's OS file lock proves no older platform process still owns these sessions.
    for agent in store.active_sessions()? {
        let session = store.load(&agent).await.map_err(core_error)?;
        if let Some(active) = session.active_run {
            if store.resuming_user_answer(&agent)? {
                ant3::session::recover_before_dispatch(store, &agent, &active).await
            } else {
                ant3::session::recover_interrupted(store, &agent, &active).await
            }
            .map_err(core_error)?;
        }
    }
    Ok(())
}
