//! Host adapters for tools assembled by a Worker.
use crate::*;
use ant3_plugin_api::tool::WorkspaceAccess;
use std::path::{Path, PathBuf};

#[derive(Clone)]
pub(crate) struct ToolHost {
    pub store: Host,
    pub run: String,
}

fn error(e: Fault) -> Error {
    Error::new(e.1)
}

impl WorkspaceAccess for ToolHost {
    fn workdir(&self, args: &Value) -> Result<Option<PathBuf>> {
        workdir(&self.store, args)
    }
    fn resolve(&self, root: &Path, path: &str) -> Result<PathBuf> {
        crate::workspaces::resolved(root, path).map_err(error)
    }
}

impl ant3_filesystem::FilesystemHost for ToolHost {
    fn skip_directory(&self, path: &Path) -> bool {
        ant3_plugin_api::environment::skip_directory(path)
    }
    fn timestamp(&self, time: std::time::SystemTime) -> Option<i64> {
        ant3_plugin_api::environment::timestamp(time)
    }
    fn read_file(&self, path: &Path) -> Result<String> {
        crate::workspaces::read_file(path).map_err(error)
    }
    fn read_publication(&self, path: &Path) -> Result<Vec<u8>> {
        crate::workspaces::read_publication(path).map_err(error)
    }
    fn commit_guard(&self, path: &Path, cancel: &CancellationToken) -> Result<Box<dyn Send>> {
        use ant3_plugin_host::{WriteGuard, WriteKey};
        let guard = WriteGuard::wait_bounded(
            WriteKey::TextCommit(path.to_owned()),
            std::time::Duration::from_secs(15),
            || cancel.is_cancelled(),
        )
        .map_err(|code| {
            if code == "cancelled" {
                Error::new("cancelled")
            } else {
                Error::new("workspace_busy")
                    .before_execution(ToolRetry::SafeAfterRefresh)
                    .explain(
                        "Another operation is writing this workspace. Wait briefly, then retry.",
                        json!({"path": path}),
                    )
            }
        })?;
        Ok(Box::new(guard))
    }
    fn start_change(
        &self,
        run: &str,
        root: &Path,
        path: &str,
        expected: Option<&str>,
    ) -> Result<Option<Box<dyn ant3_filesystem::FileChange>>> {
        Ok(
            crate::workspaces::changes::FileChange::start(&self.store, run, root, path, expected)
                .map_err(|fault| {
                    if fault.1 == "edit_conflict" {
                        Error::new("edit_conflict").before_execution(ToolRetry::SafeAfterRefresh).explain(
                            "Read the existing file with file.read, reconcile any changes, and retry with its exact digest as expected_digest. For a new file, omit expected_digest.",
                            json!({"path":path,"field":"expected_digest"}),
                        )
                    } else if fault.1 == "workspace_busy" {
                        Error::new("workspace_busy").before_execution(ToolRetry::SafeAfterRefresh).explain(
                            "A shell command is currently writing this workspace. Wait for it to finish, then retry.",
                            json!({"path":path}),
                        )
                    } else {
                        error(fault)
                    }
                })?
                .map(|change| Box::new(change) as Box<dyn ant3_filesystem::FileChange>),
        )
    }
}

impl ant3_filesystem::FileChange for crate::workspaces::changes::FileChange {
    fn finish(self: Box<Self>, digest: &str) -> Result<()> {
        (*self).finish(digest).map_err(error)
    }
}

#[async_trait::async_trait]
impl ant3_shell::ShellHost for ToolHost {
    async fn track_command(
        &self,
        delivery: &str,
        root: &Path,
        cancel: CancellationToken,
    ) -> Result<Option<Box<dyn ant3_shell::CommandChange>>> {
        Ok(
            crate::workspaces::changes::CommandChange::start(&self.store, delivery, root, cancel)
                .await?
                .map(|change| Box::new(change) as Box<dyn ant3_shell::CommandChange>),
        )
    }
}

#[async_trait::async_trait]
impl ant3_shell::CommandChange for crate::workspaces::changes::CommandChange {
    fn set_temp(&self, command: &mut tokio::process::Command) {
        self.set_temp(command);
    }
    async fn finish(self: Box<Self>) -> bool {
        (*self).finish().await
    }
}

impl ant3_search::WebHost for ToolHost {
    fn deepseek_search_api_key(&self) -> Result<Option<String>> {
        self.store.deepseek_search_api_key().map_err(error)
    }
    fn search_runtime_config(&self) -> Result<Value> {
        self.store.search_runtime_config().map_err(error)
    }
    fn load_browser_profile_cookies(&self) -> Result<Option<String>> {
        self.store.load_browser_profile_cookies().map_err(error)
    }
    fn save_browser_profile_cookies(&self, cookies_json: &str) -> Result<()> {
        self.store.save_browser_profile_cookies(cookies_json).map_err(error)
    }
    fn search_api_setting(&self, key: &str) -> Result<Option<String>> {
        self.store.search_api_setting(key).map_err(error)
    }
    fn search_api_enabled(&self, key: &str) -> Result<bool> {
        self.store.search_api_enabled(key).map_err(error)
    }
    fn list_sources(&self, args: &Value) -> Result<Value> {
        self.store.list_sources(args).map_err(error)
    }
    fn change_source(&self, change: ant3_plugin_api::source::Change, key: &str) -> Result<Value> {
        self.store.change_source(change, key).map_err(error)
    }
    fn observe_site(&self, host: &str, outcome: &str, kind: Option<&str>) -> Result<()> {
        self.store.observe_site(host, outcome, kind).map_err(error)
    }
    fn mark_useful_site(&self, host: &str, kind: Option<&str>, topics: &[&str]) -> Result<()> {
        self.store
            .mark_useful_site(host, kind, topics)
            .map_err(error)
    }
    fn public_page(
        &self,
        run: &str,
        url: &str,
    ) -> Option<(i64, Arc<ant3_search::PublicPage>, bool)> {
        self.store.public_page(run, url)
    }
    fn remember_public_page(&self, run: &str, page: ant3_search::PublicPage) {
        self.store.remember_public_page(run, page);
    }
    fn web_snapshot_reference(&self, run: &str, reference: &str, searching: bool) -> Result<Option<(String, String)>> {
        self.store.web_snapshot_reference(run, reference, searching).map_err(error)
    }
    fn peer_web_receipt(&self, run: &str, url: &str) -> Result<Option<Value>> {
        self.store.peer_web_receipt(run, url).map_err(error)
    }
}

impl ToolHost {
    pub(super) fn record_plan(&self, steps: &[Value]) -> Result<()> {
        self.store
            .record("execution.plan_updated", &self.run, json!({"steps":steps}))
            .map_err(error)
            .map(|_| ())
    }
}

impl ant3_automation::AutomationHost for ToolHost {
    fn execute(&self, name: &str, args: Value) -> Result<Value> {
        self.store
            .execute_automation(&self.run, name, args)
            .map_err(error)
    }
}

impl ant3_skill_management::SkillManagementHost for ToolHost {
    fn execute(&self, name: &str, args: Value) -> Result<Value> {
        self.store.manage_skill(&self.run, name, args).map_err(error)
    }
}

impl ant3_analysis::AnalysisHost for ToolHost {
    fn snapshot_rows(
        &self,
        path: &Path,
        query: &str,
        cancel: CancellationToken,
    ) -> Result<Vec<Value>> {
        ant3_storage::repositories::snapshot::read_rows(path, query, move || cancel.is_cancelled())
            .map_err(|error| Error::new(error.1))
    }
}

use crate::workspaces::LocalWorkspace;
use ant3_plugin_api::workspace::{PublishInput, WriteInput};
use ant3_workspace::WorkspaceCommand;

pub(super) struct BrowserHost {
    pub(super) root: std::path::PathBuf,
}

impl ant3_browser::BrowserHost for BrowserHost {
    fn resolve(&self, path: &str) -> ant3_plugin_api::Result<std::path::PathBuf> {
        crate::workspaces::resolved(&self.root, path).map_err(|error| error.1)
    }

    fn proxy(&self) -> ant3_plugin_api::Result<Option<String>> {
        ant3_search::web::proxy().map_err(|error| error.code)
    }


}

#[derive(Clone)]
pub(super) struct KnowledgeHost {
    store: Host,
}

impl ant3_plugin_api::context::KnowledgeToolHost for KnowledgeHost {
    fn folders(&self) -> ant3_plugin_api::Result<Vec<ant3_plugin_api::environment::Folder>> {
        self.store
            .colony_folders()
            .map_err(|error| error.1.to_owned())
    }

    fn authorize_run(&self, run: &str) -> ant3_plugin_api::Result<()> {
        self.store
            .authorize_colony_environment_run(run)
            .map_err(|error| error.1.to_owned())
    }

    fn search_knowledge(
        &self,
        run: &str,
        mode: ant3_plugin_api::context::RunScopeMode,
        query: &ant3_plugin_api::environment::Search,
    ) -> ant3_plugin_api::Result<Value> {
        self.store
            .search_knowledge_for_run(run, mode, query)
            .map_err(|error| error.1.to_owned())
    }

    fn read_knowledge(
        &self,
        run: &str,
        mode: ant3_plugin_api::context::RunScopeMode,
        id: &str,
    ) -> ant3_plugin_api::Result<Value> {
        self.store
            .read_knowledge_for_run(run, mode, id)
            .map_err(|error| error.1.to_owned())
    }

    fn save_knowledge(
        &self,
        run: &str,
        mode: ant3_plugin_api::context::RunScopeMode,
        id: Option<&str>,
        title: &str,
        text: &str,
        scope: Option<ant3_plugin_api::context::RecordScope>,
        aliases: Vec<String>,
    ) -> ant3_plugin_api::Result<Value> {
        self.store
            .save_knowledge_for_run(run, mode, id, title, text, scope, aliases)
            .map_err(|error| error.1.to_owned())
    }
}

#[derive(Clone)]
pub(super) struct MemoryHostAdapter {
    store: Host,
}

impl ant3_plugin_api::context::MemoryToolHost for MemoryHostAdapter {
    fn search_memories(
        &self,
        run: &str,
        mode: ant3_plugin_api::context::RunScopeMode,
        query: &str,
        scope: Option<ant3_plugin_api::context::RecordScope>,
        limit: usize,
    ) -> ant3_plugin_api::Result<Value> {
        self.store
            .search_memories_for_run(run, mode, query, scope, limit)
            .map_err(|error| error.1.to_owned())
    }

    fn read_memory(
        &self,
        run: &str,
        mode: ant3_plugin_api::context::RunScopeMode,
        id: &str,
    ) -> ant3_plugin_api::Result<Value> {
        self.store
            .read_memory_for_run(run, mode, id)
            .map_err(|error| error.1.to_owned())
    }

    fn save_memory(
        &self,
        run: &str,
        mode: ant3_plugin_api::context::RunScopeMode,
        id: Option<&str>,
        title: &str,
        text: &str,
        scope: Option<ant3_plugin_api::context::RecordScope>,
    ) -> ant3_plugin_api::Result<Value> {
        self.store
            .save_memory_for_run(run, mode, id, title, text, scope)
            .map_err(|error| error.1.to_owned())
    }
}

#[derive(Clone)]
pub(super) struct HistoryHost {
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

pub(super) fn knowledge_host(store: &Host) -> Arc<KnowledgeHost> {
    Arc::new(KnowledgeHost {
        store: store.clone(),
    })
}

pub(super) fn memory_host(store: &Host) -> Arc<MemoryHostAdapter> {
    Arc::new(MemoryHostAdapter {
        store: store.clone(),
    })
}

pub(super) fn history_host(store: &Host) -> Arc<HistoryHost> {
    Arc::new(HistoryHost {
        store: store.clone(),
    })
}

pub(super) struct WorkspaceHost {
    pub(super) store: Host,
    pub(super) run: String,
}

impl ant3_workspace::WorkspaceHost for WorkspaceHost {
    fn prepare(&self, args: &mut Value) -> Result<Option<PathBuf>> {
        let directory = workdir(&self.store, args)?;
        if let Some(fields) = args.as_object_mut() {
            fields.remove("workdir");

        }
        Ok(directory)
    }

    fn execute(&self, directory: Option<PathBuf>, command: WorkspaceCommand) -> Result<Value> {
        let store = &self.store;
        let run = &self.run;
        let workspace = LocalWorkspace::in_directory(store, directory);
        match command {
            WorkspaceCommand::List { path, offset } => store
                .workspace_instance_for_run(run)
                .and_then(|id| workspace.workspace_page(&id, &path, offset)),
            WorkspaceCommand::Read { path } => workspace.run_workspace_read(run, &path),
            WorkspaceCommand::Write {
                path,
                content,
                key,
                expected,
            } => workspace.write_version(
                run,
                &WriteInput { path, content },
                &key,
                expected.as_deref(),
            ),
            WorkspaceCommand::Import {
                path,
                artifact,
                key,
            } => workspace.import_artifact(run, &artifact, &path, &key),
            WorkspaceCommand::Publish {
                name,
                path,
                value,
                key,
            } => {
                workspace.publish_workspace_artifact(run, &PublishInput { name, path, value }, &key)
            }
            WorkspaceCommand::Artifacts => store.run_workspace_artifacts(run),
            WorkspaceCommand::History { query, offset } => {
                store.workshop_history(run, &query, offset)
            }
            WorkspaceCommand::ReadArtifact { id } => store.read_workspace_artifact(run, &id),
        }
        .map_err(|e| Error::new(e.1))
    }
}

pub(crate) fn workdir(store: &Host, args: &Value) -> ant3::Result<Option<PathBuf>> {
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
