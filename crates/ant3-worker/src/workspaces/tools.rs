use super::LocalWorkspace;
use ant3::{CancellationToken, Context, Error, Result, Tool, ToolOutput, ToolSpec};
use ant3_platform::{
    store::Store,
    workspaces::{PublishInput, WriteInput, tool_specs},
};
use serde::Deserialize;
use serde_json::Value;
use std::sync::Arc;

pub fn tools(store: Store, run: &str) -> Vec<Arc<dyn Tool>> {
    tool_specs()
        .enumerate()
        .map(|(index, spec)| {
            Arc::new(WorkspaceTool {
                store: store.clone(),
                run: run.into(),
                index,
                spec,
            }) as Arc<dyn Tool>
        })
        .collect()
}
struct WorkspaceTool {
    store: Store,
    run: String,
    index: usize,
    spec: ToolSpec,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PathInput {
    path: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Write {
    path: String,
    content: String,
    command_key: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Publish {
    name: String,
    #[serde(default)]
    path: Option<String>,
    #[serde(default)]
    value: Option<Value>,
    command_key: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Artifact {
    artifact_id: String,
}
fn decode<T: serde::de::DeserializeOwned>(args: Value) -> Result<T> {
    serde_json::from_value(args).map_err(|_| Error::new("invalid_arguments"))
}
#[async_trait::async_trait]
impl Tool for WorkspaceTool {
    fn spec(&self) -> ToolSpec {
        self.spec.clone()
    }
    fn parallel_safe(&self) -> bool {
        self.index != 2 && self.index != 3
    }
    async fn execute(
        &self,
        _: &Context,
        args: Value,
        cancel: CancellationToken,
    ) -> Result<ToolOutput> {
        if cancel.is_cancelled() {
            return Err(Error::new("cancelled"));
        }
        let workspace = LocalWorkspace::new(&self.store);
        let result = match self.index {
            0 => {
                let i: PathInput = decode(args)?;
                workspace.run_workspace_files(&self.run, &i.path)
            }
            1 => {
                let i: PathInput = decode(args)?;
                workspace.run_workspace_read(&self.run, &i.path)
            }
            2 => {
                let i: Write = decode(args)?;
                workspace.workspace_write(
                    &self.run,
                    &WriteInput {
                        path: i.path,
                        content: i.content,
                    },
                    &i.command_key,
                )
            }
            3 => {
                let i: Publish = decode(args)?;
                workspace.publish_workspace_artifact(
                    &self.run,
                    &PublishInput {
                        name: i.name,
                        path: i.path,
                        value: i.value,
                    },
                    &i.command_key,
                )
            }
            4 => {
                if args.as_object().is_none_or(|o| !o.is_empty()) {
                    return Err(Error::new("invalid_arguments"));
                }
                self.store.run_workspace_artifacts(&self.run)
            }
            _ => {
                let i: Artifact = decode(args)?;
                self.store
                    .read_workspace_artifact(&self.run, &i.artifact_id)
            }
        }
        .map_err(|e| Error::new(e.1))?;
        Ok(ToolOutput {
            content: result,
            changed: self.index == 2 || self.index == 3,
        })
    }
}
