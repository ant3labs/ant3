use super::*;
pub(super) fn core_error(error: Error) -> Fault {
    fault(500, &error.code)
}

pub async fn recover_sessions(store: &Host) -> PResult<()> {
    // The daemon's OS file lock proves no older platform process still owns these sessions.
    for agent in store.active_sessions()? {
        let session = store.load(&agent).await.map_err(core_error)?;
        if let Some(active) = session.active_run {
            let effects = store
                .tool_effect_statuses(&active)?
                .into_iter()
                .map(|(call_id, status)| {
                    let resolution = match status.as_str() {
                        "committed" => ant3::session::ToolEffectResolution::Committed,
                        "not_started" => ant3::session::ToolEffectResolution::NotStarted,
                        _ => ant3::session::ToolEffectResolution::Unknown,
                    };
                    (call_id, resolution)
                })
                .collect();
            ant3::session::recover_before_dispatch_with(store, &agent, &active, &effects)
                .await
                .map_err(core_error)?;
        }
    }
    Ok(())
}
