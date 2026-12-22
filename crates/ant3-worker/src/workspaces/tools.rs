//! Host-side workspace scope, version checks and persistent operations.
use super::LocalWorkspace;
use ant3::{Error, Result};
use ant3_platform::store::Store;
use ant3_plugin_api::workspace::{PublishInput, WriteInput};
use ant3_workspace::WorkspaceCommand;
use serde_json::Value;
use std::{path::PathBuf, sync::Arc};

struct WorkspaceHost {
    store: Store,
    run: String,
}

impl ant3_workspace::WorkspaceHost for WorkspaceHost {
    fn prepare(&self, args: &mut Value) -> Result<Option<PathBuf>> {
        let directory = crate::colony_memory::workdir(&self.store, args)?;
        if let Some(fields) = args.as_object_mut() {
            fields.remove("workdir");
            // The same relative path in two projects must not replay the other project's receipt.
            if let Some(dir) = &directory
                && let Some(key) = fields.get_mut("command_key")
                && let Some(raw) = key.as_str().filter(|s| {
                    !s.is_empty() && s.len() <= ant3_plugin_api::identity::COMMAND_KEY_BYTES
                })
            {
                *key = Value::String(super::digest(
                    serde_json::to_vec(&(dir, raw)).map_err(|_| Error::new("invalid_arguments"))?,
                ));
            }
        }
        Ok(directory)
    }

    fn execute(&self, directory: Option<PathBuf>, command: WorkspaceCommand) -> Result<Value> {
        let store = &self.store;
        let run = &self.run;
        let workspace = LocalWorkspace { store, directory };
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

pub fn plugin(store: Store, run: &str) -> ant3_plugin_api::StaticPlugin {
    ant3_workspace::plugin(Arc::new(WorkspaceHost {
        store,
        run: run.into(),
    }))
}
