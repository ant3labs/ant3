use ant3_plugin_api::tool::*;
use ant3_plugin_api::{CancellationToken, StaticPlugin};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};
mod search;
pub mod text;

const MAX_BYTES: usize = 8 * 1024 * 1024;

pub fn digest(content: impl AsRef<[u8]>) -> String {
    format!(
        "sha256:{}",
        Sha256::digest(content.as_ref())
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>()
    )
}

pub trait FileChange: Send {
    fn finish(self: Box<Self>, digest: &str) -> Result<()>;
}

pub trait FilesystemHost: WorkspaceAccess {
    fn skip_directory(&self, path: &Path) -> bool;
    fn timestamp(&self, time: std::time::SystemTime) -> Option<i64>;
    fn read_file(&self, path: &Path) -> Result<String>;
    fn read_publication(&self, path: &Path) -> Result<Vec<u8>>;
    fn commit_guard(&self, path: &Path, cancel: &CancellationToken) -> Result<Box<dyn Send>>;
    fn start_change(
        &self,
        run: &str,
        root: &Path,
        path: &str,
        expected: Option<&str>,
    ) -> Result<Option<Box<dyn FileChange>>>;
}

pub fn plugin(host: Arc<dyn FilesystemHost>, root: PathBuf) -> StaticPlugin {
    let tools = ["file.read", "file.write", "file.edit", "file.patch", "file.find", "file.grep"]
        .into_iter()
        .map(|name| {
            Arc::new(FileTool {
                name,
                host: host.clone(),
                root: root.clone(),
            }) as Arc<dyn Tool>
        })
        .collect();
    StaticPlugin::from_tools("ant3-filesystem", tools)
}

struct FileTool {
    name: &'static str,
    host: Arc<dyn FilesystemHost>,
    root: PathBuf,
}

#[async_trait::async_trait]
impl Tool for FileTool {
    fn spec(&self) -> ToolSpec {
        match self.name {
            "file.find" | "file.grep" => search::spec(self.name),
            name => text::spec(name),
        }
    }
    fn parallel_safe(&self) -> bool {
        matches!(self.name, "file.read" | "file.find" | "file.grep")
    }
    fn effect_policy(&self) -> ToolEffectPolicy {
        if self.name == "file.read" {
            ToolEffectPolicy::ReadOnly
        } else {
            // File mutations are guarded by expected_digest/create_only, so a
            // replay either applies the same change or fails as a conflict.
            ToolEffectPolicy::Idempotent
        }
    }
    async fn execute(
        &self,
        context: &Context,
        mut args: Value,
        cancel: CancellationToken,
    ) -> Result<ToolOutput> {
        let root = self
            .host
            .workdir(&args)?
            .unwrap_or_else(|| self.root.clone());
        args.as_object_mut()
            .ok_or_else(|| Error::new("invalid_arguments"))?
            .remove("workdir");
        let host = self.host.clone();
        let name = self.name;
        let run = context
            .event_id
            .split(":resume:")
            .next()
            .unwrap()
            .to_owned();
        tokio::task::spawn_blocking(move || {
            if matches!(name, "file.find" | "file.grep") {
                return Ok(ToolOutput {
                    content: search::search(host, root, name, args, cancel)?,
                    changed: false,
                });
            }
            let change = if name != "file.read" {
                host.start_change(
                    &run,
                    &root,
                    args["path"].as_str().unwrap_or_default(),
                    args["expected_digest"].as_str(),
                )?
            } else {
                None
            };
            if change.is_some() && name == "file.write" && args.get("expected_digest").is_none() {
                args["create_only"] = json!(true);
            }
            let result = text::run(host.as_ref(), &root, name, args, cancel)?;
            if let Some(change) = change {
                change.finish(result.content["digest"].as_str().unwrap()).map_err(Error::after_commit)?;
            }
            Ok(result)
        })
        .await
        .map_err(|_| Error::new("workspace_operation_failed"))?
    }
}
