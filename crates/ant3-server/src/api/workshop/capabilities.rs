use super::*;

pub(crate) fn capabilities(app: &App) -> ant3_storage::error::PResult<Value> {
    local_capabilities(
        &app.store,
        &app.worker_host,
        app.store
            .configured_models(&app.models)
            .1
            .default_provider()
            .is_some(),
    )
}
pub(crate) fn local_capabilities(
    store: &Store,
    worker_host: &ant3_platform::worker_runtime::Host,
    model: bool,
) -> ant3_storage::error::PResult<Value> {
    let folders = store
        .colony_folders()?
        .into_iter()
        .filter_map(|f| {
            std::path::Path::new(&f.path)
                .file_name()?
                .to_str()
                .map(|s| digest(&json!(s.to_lowercase())))
        })
        .collect::<Vec<_>>();
    let settings = store.settings_config()?;
    let permissions = settings.ant_permissions;
    let cost = settings.energy.unknown_cost.max(1);
    let effective = store
        .workshop_permissions(ant3_platform::collaboration::workshop::roles::AntKind::Worker)?;
    let (worker, version) = ant3_platform::collaboration::workshop::roles::AntKind::Worker.preset();
    let configuration = store.preset_configuration(worker, version)?;
    let tools = store
        .native_work_tool_specs()?
        .into_iter()
        .filter(|spec| {
            model
                && !configuration.agent_only
                && configuration.allows_tool(false, effective, &spec.name)
        })
        .map(|spec| spec.name)
        .collect::<Vec<_>>();
    let temporary_workspace_tools = ant3_platform::worker_runtime::temporary_workspace_tools(worker_host);
    let busy = store.running_workshop_tasks()?;
    Ok(
        json!({"os":std::env::consts::OS,"arch":std::env::consts::ARCH,"device_kind":crate::link::device_kind(),
        "model":model,"worker_protocol_version":ant3_platform::worker_runtime::WORKER_PROTOCOL_VERSION,"temporary_workspace_v1":!temporary_workspace_tools.is_empty(),"temporary_workspace_tools":temporary_workspace_tools,"tools":tools,
        "permissions":permissions,"effective":effective,"cost":cost,"free":(settings.concurrency.max_concurrent_runs as usize).saturating_sub(busy),"folders":folders,
        "xcode":std::path::Path::new("/Applications/Xcode.app/Contents/Developer").exists()}),
    )
}
