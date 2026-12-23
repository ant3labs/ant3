use crate::Host;
use ant3_plugin_api::Plugin;
use ant3_plugin_host::{AuthorizedRegistry, PluginGrant, PluginHost};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub const STDIO_FLAG: &str = "--colony-environment-mcp";

#[derive(Clone)]
struct KnowledgeHost {
    store: Host,
}

impl ant3_plugin_api::environment::SearchHost for KnowledgeHost {
    fn folders(&self) -> ant3_plugin_api::Result<Vec<ant3_plugin_api::environment::Folder>> {
        self.store
            .colony_folders()
            .map_err(|error| error.1.to_owned())
    }

    fn authorize_run(&self, run: &str) -> ant3_plugin_api::Result<()> {
        self.store
            .read_board_view(run, 0, 1, false)
            .map(|_| ())
            .map_err(|error| error.1.to_owned())
    }

    fn search(
        &self,
        run: &str,
        query: &ant3_plugin_api::environment::Search,
    ) -> ant3_plugin_api::Result<Value> {
        self.store
            .search_colony_environment_for_run(run, query)
            .map_err(|error| error.1.to_owned())
    }
}

#[derive(Clone)]
struct HistoryHost {
    store: Host,
}

impl ant3_plugin_api::history::LookupHost for HistoryHost {
    fn has_history(&self) -> ant3_plugin_api::Result<bool> {
        self.store
            .has_imported_history()
            .map_err(|error| error.1.to_owned())
    }

    fn lookup(
        &self,
        run: &str,
        query: ant3_plugin_api::history::Lookup,
    ) -> ant3_plugin_api::Result<Value> {
        self.store
            .lookup_imported_history(run, query)
            .map_err(|error| error.1.to_owned())
    }
}

fn knowledge_host(store: &Host) -> Arc<KnowledgeHost> {
    Arc::new(KnowledgeHost {
        store: store.clone(),
    })
}

fn history_host(store: &Host) -> Arc<HistoryHost> {
    Arc::new(HistoryHost {
        store: store.clone(),
    })
}

pub(super) fn knowledge_available(store: &Host) -> bool {
    ant3_knowledge::available(knowledge_host(store).as_ref())
}

pub(super) fn history_available(store: &Host) -> bool {
    ant3_memory::available(history_host(store).as_ref())
}

pub(super) fn knowledge_guidance(
    store: &Host,
    external: bool,
    tool: &str,
    template: &str,
) -> ant3_storage::error::PResult<String> {
    ant3_knowledge::guidance(knowledge_host(store).as_ref(), external, tool, template)
        .map_err(|error| ant3_storage::error::fault(500, &error))
}

pub(super) fn history_guidance(tool: &str) -> String {
    ant3_memory::guidance(tool)
}

pub(super) fn run_plugins(
    store: &Host,
    run: &str,
    include_knowledge: bool,
    include_history: bool,
) -> Vec<ant3_plugin_api::StaticPlugin> {
    let mut plugins = Vec::new();
    if include_knowledge {
        plugins.push(ant3_knowledge::plugin(knowledge_host(store), run));
    }
    if include_history {
        plugins.push(ant3_memory::plugin(history_host(store), run));
    }
    plugins
}

pub(super) fn mcp_tools(
    store: &Host,
    run: &str,
    knowledge: bool,
    history: bool,
) -> ant3_plugin_api::Result<(PluginHost, AuthorizedRegistry)> {
    let mut host = PluginHost::default();
    let mut grant = PluginGrant::for_run(run);
    if knowledge {
        let plugin = ant3_knowledge::mcp_plugin(knowledge_host(store), run);
        grant = grant.plugin(&plugin.manifest().id);
        host.register(Arc::new(plugin))?;
    }
    if history {
        let plugin = ant3_memory::mcp_plugin(history_host(store), run);
        grant = grant.plugin(&plugin.manifest().id);
        host.register(Arc::new(plugin))?;
    }
    host.start_all()?;
    let tools = host.authorize(&grant)?;
    Ok((host, tools))
}

pub(super) fn workdir(store: &Host, args: &Value) -> ant3::Result<Option<PathBuf>> {
    let Some(value) = args.get("workdir").filter(|v| !v.is_null()) else {
        return Ok(None);
    };
    let invalid = || ant3::Error::new("invalid_workspace_directory");
    let path = Path::new(value.as_str().ok_or_else(invalid)?);
    if !path.is_absolute()
        || path
            .components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return Err(invalid());
    }
    let folders = store.colony_folders().map_err(|e| ant3::Error::new(e.1))?;
    if !folders.iter().any(|f| path.starts_with(&f.path))
        || !path
            .canonicalize()
            .is_ok_and(|actual| actual == path && actual.is_dir())
    {
        return Err(invalid());
    }
    Ok(Some(path.to_owned()))
}
