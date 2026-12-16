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
struct ListInput {
    path: String,
    #[serde(default)]
    offset: usize,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct HistoryInput {
    history_query: String,
    #[serde(default)]
    offset: u32,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Write {
    path: String,
    content: Option<String>,
    expected_digest: Option<String>,
    artifact_id: Option<String>,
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
    offset: Option<usize>,
    limit: Option<usize>,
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
        let store = self.store.clone();
        let run = self.run.clone();
        let index = self.index;
        let result = tokio::task::spawn_blocking(move || {
            if cancel.is_cancelled() {
                return Err(Error::new("cancelled"));
            }
            execute(&store, &run, index, args)
        })
            .await
            .map_err(|_| Error::new("workspace_operation_failed"))??;
        Ok(ToolOutput {
            content: result,
            changed: self.index == 2 || self.index == 3,
        })
    }
}

fn execute(store: &Store, run: &str, index: usize, mut args: Value) -> Result<Value> {
    let directory = crate::colony_memory::workdir(store, &args)?;
    if let Some(fields) = args.as_object_mut() {
        fields.remove("workdir");
        // The same relative path in two projects must not replay the other project's receipt.
        if let Some(dir) = &directory
            && let Some(key) = fields.get_mut("command_key")
            && let Some(raw) = key.as_str().filter(|s| !s.is_empty() && s.len() <= ant3_platform::limits::COMMAND_KEY_BYTES)
        {
            *key = Value::String(super::digest(serde_json::to_vec(&(dir, raw)).map_err(|_| Error::new("invalid_arguments"))?));
        }
    }
    let workspace = LocalWorkspace { store, directory };
    match index {
        0 => {
            let i: ListInput = decode(args)?;
            store.workspace_instance_for_run(run).and_then(|id|workspace.workspace_page(&id,&i.path,i.offset))
        }
        1 => {
            let i: PathInput = decode(args)?;
            workspace.run_workspace_read(run, &i.path)
        }
        2 => {
            let i: Write = decode(args)?;
            match (i.content, i.artifact_id) {
                (Some(content), None) => workspace.write_version(
                    run, &WriteInput { path: i.path, content }, &i.command_key, i.expected_digest.as_deref(),
                ),
                (None, Some(id)) if workspace.directory.is_none() && i.expected_digest.is_none() =>
                    workspace.import_artifact(run, &id, &i.path, &i.command_key),
                _ => return Err(Error::new("invalid_arguments")),
            }
        }
        3 => {
            let i: Publish = decode(args)?;
            workspace.publish_workspace_artifact(
                run,
                &PublishInput {
                    name: i.name,
                    path: i.path,
                    value: i.value,
                },
                &i.command_key,
            ).map(|mut receipt| {
                if receipt["integrity_verified"] == true {
                    receipt["guidance"] = "File published. Cite name and ID with the key outcome and limits. Avoid duplicating its contents unless the user asked for full text in chat.".into();
                }
                receipt
            })
        }
        4 => {
            if args.as_object().is_some_and(|o| o.is_empty()) {
                store.run_workspace_artifacts(run)
            } else {
                let i: HistoryInput = decode(args)?;
                store.workshop_history(run, &i.history_query, i.offset)
            }
        }
        _ => {
            let i: Artifact = decode(args)?;
            store.read_workspace_artifact(run, &i.artifact_id).and_then(|file| artifact_page(file, &i))
        }
    }
    .map_err(|e| match e.1.as_str() {
        "peer_evidence_requires_review" => Error::new(e.1).explain(
            "Publication deferred. Check the reopened evidence, assess only affected areas and retry the verified file with the same key.",
            serde_json::json!({"published":false})),
        _ => Error::new(e.1),
    })
}

fn artifact_page(mut file: Value, i: &Artifact) -> ant3_platform::domain::PResult<Value> {
    if i.limit.is_some() || i.offset.is_some() {
        let offset = i.offset.unwrap_or(0);
        let limit = i.limit.unwrap_or(4000);
        if !(1..=ant3_platform::limits::BOARD_RESULT_PAGE_CHARS).contains(&limit) {
            return Err(ant3_platform::domain::fault(400, "invalid_artifact_page"));
        }
        if let Some(text) = file["content"].as_str() {
            let mut chars = text.chars().skip(offset);
            let page: String = chars.by_ref().take(limit).collect();
            let next = chars.next().map(|_| offset.saturating_add(limit));
            file.as_object_mut().unwrap().remove("value");
            file["content"] = serde_json::json!(page);
            file["offset"] = serde_json::json!(offset);
            file["next_offset"] = serde_json::json!(next);
        }
    }
    Ok(file)
}

#[test]
fn artifact_offsets_are_characters_and_partial_json_has_no_full_copy() {
    let file = serde_json::json!({"content":"原文\n资料1","value":{"extra":true}});
    let mut request = Artifact {
        artifact_id: "test".into(),
        offset: Some(3),
        limit: Some(2),
    };
    let page = artifact_page(file.clone(), &request).unwrap();
    assert_eq!(page["content"], "资料");
    assert_eq!(page["next_offset"], 5);
    assert!(page.get("value").is_none());
    request.offset = Some(5);
    let last = artifact_page(file, &request).unwrap();
    assert_eq!(last["content"], "1");
    assert!(last["next_offset"].is_null());
}
