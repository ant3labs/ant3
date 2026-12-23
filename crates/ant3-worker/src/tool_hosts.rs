use super::*;
use ant3_plugin_api::tool::WorkspaceAccess;
use std::path::{Path, PathBuf};

#[derive(Clone)]
pub(super) struct ToolHost {
    pub store: Host,
    pub run: String,
}

fn error(e: Fault) -> Error {
    Error::new(e.1)
}

impl WorkspaceAccess for ToolHost {
    fn workdir(&self, args: &Value) -> Result<Option<PathBuf>> {
        crate::colony_memory::workdir(&self.store, args)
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
    fn commit_guard(&self, path: &Path) -> Box<dyn Send> {
        use ant3_plugin_host::{WriteGuard, WriteKey};
        Box::new(WriteGuard::wait(WriteKey::TextCommit(path.to_owned())))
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
                .map_err(error)?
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
        paths: &Value,
    ) -> Result<Option<Box<dyn ant3_shell::CommandChange>>> {
        Ok(
            crate::workspaces::changes::CommandChange::start(&self.store, delivery, root, paths)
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
    async fn finish(self: Box<Self>) {
        (*self).finish().await;
    }
}

impl ant3_search::WebHost for ToolHost {
    fn deepseek_search_api_key(&self) -> Result<Option<String>> {
        self.store.deepseek_search_api_key().map_err(error)
    }
    fn information_sources(&self, args: &Value) -> Result<Value> {
        self.store.information_sources(args).map_err(error)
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
    fn peer_web_receipt(&self, run: &str, url: &str) -> Result<Option<Value>> {
        self.store.peer_web_receipt(run, url).map_err(error)
    }
}

impl ant3_session::SessionHost for ToolHost {
    fn record_plan(&self, steps: &[Value]) -> Result<()> {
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
