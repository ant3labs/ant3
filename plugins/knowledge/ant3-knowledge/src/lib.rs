use ant3_plugin_api::context::{
    KnowledgeSaveInput, KnowledgeToolHost, RecordScope, RunScopeMode,
};
use ant3_plugin_api::environment::Search;
use ant3_plugin_api::{Capability, Output, PluginKind, PluginManifest, Spec, StaticPlugin};
pub use ant3_plugin_api::Result;
use serde_json::{Value, json};
use std::sync::Arc;

pub mod harvest;
pub mod knowledge;
pub mod search;
mod subject;

pub use knowledge::*;
pub use search::tokens;

pub const PLUGIN_ID: &str = "ant3-knowledge";
pub const TOOL_NAME: &str = "knowledge.search";
pub const TOOL_READ: &str = "knowledge.read";
pub const TOOL_SAVE: &str = "knowledge.save";

const SEARCH_DESCRIPTION: &str = "Search scoped knowledge items and indexed local workspace files (path + content FTS5). Use source='knowledge' for saved facts/notes, source='files' for authorized local folders (with optional folder_id, extensions, kind, count_only, folders_only), or source='all' (default) to search both. Use knowledge.read(id) for full knowledge text or file.read for full file contents.";

fn search_parameters() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "properties": {
            "query": {"type": "string", "maxLength": 512},
            "source": {"type": "string", "enum": ["all", "knowledge", "files"], "description": "Search both knowledge base and indexed local files (default), or restrict to one."},
            "scope": {"type": "string", "enum": ["personal", "colony"], "description": "Optional knowledge scope filter within this run's readable scopes."},
            "folders_only": {"type": "boolean", "description": "List configured workspace roots and index status instead of matching entries."},
            "folder_id": {"type": "string"},
            "kind": {"enum": ["file", "directory"]},
            "extensions": {"type": "array", "items": {"type": "string"}, "maxItems": 64},
            "modified_since": {"type": "integer", "description": "Inclusive Unix seconds."},
            "modified_before": {"type": "integer", "description": "Exclusive Unix seconds."},
            "count_only": {"type": "boolean", "description": "Return indexed file count instead of entries. Check incomplete_folders."},
            "offset": {"type": "integer", "minimum": 0}
        }
    })
}

pub fn folder_page(host: &dyn KnowledgeToolHost, offset: usize) -> Result<Value> {
    let folders = host.folders()?;
    let mut page = Vec::new();
    let mut bytes = 0;
    for folder in folders.iter().skip(offset).take(ENVIRONMENT_PAGE_SIZE) {
        let row = json!({"folder_id": folder.id, "path": folder.path, "index_status": folder.state});
        bytes += row.to_string().len();
        if bytes > 8192 && !page.is_empty() {
            break;
        }
        page.push(row);
    }
    let next = offset.saturating_add(page.len());
    Ok(json!({"folders": page, "next_offset": (next < folders.len()).then_some(next)}))
}

fn search_capability(
    host: Arc<dyn KnowledgeToolHost>,
    run: String,
    mode: RunScopeMode,
) -> Capability {
    Capability::new(
        Spec {
            name: TOOL_NAME.into(),
            description: SEARCH_DESCRIPTION.into(),
            parameters: search_parameters(),
            mutates: false,
            parallel_safe: true,
        },
        move |mut arguments, _| {
            let service = host.clone();
            let run = run.clone();
            async move {
                let folders_only = arguments
                    .as_object_mut()
                    .and_then(|object| object.remove("folders_only"))
                    == Some(json!(true));
                let search: Search = serde_json::from_value(arguments)
                    .map_err(|_| "invalid_knowledge_search".to_owned())?;
                tokio::task::spawn_blocking(move || {
                    if folders_only {
                        service.authorize_run(&run)?;
                        folder_page(service.as_ref(), search.offset).map(Output::read)
                    } else {
                        service
                            .search_knowledge(&run, mode, &search)
                            .map(Output::read)
                    }
                })
                .await
                .map_err(|_| "knowledge_search_unavailable".to_owned())?
            }
        },
    )
}

fn read_capability(
    host: Arc<dyn KnowledgeToolHost>,
    run: String,
    mode: RunScopeMode,
) -> Capability {
    Capability::new(
        Spec {
            name: TOOL_READ.into(),
            description: "Read the complete text, provenance, and metadata of a knowledge item by id.".into(),
            parameters: json!({
                "type": "object",
                "additionalProperties": false,
                "required": ["id"],
                "properties": {
                    "id": {"type": "string", "maxLength": 128}
                }
            }),
            mutates: false,
            parallel_safe: true,
        },
        move |arguments, _| {
            let service = host.clone();
            let run = run.clone();
            async move {
                let id = arguments["id"]
                    .as_str()
                    .ok_or_else(|| "invalid_knowledge_id".to_owned())?
                    .to_owned();
                tokio::task::spawn_blocking(move || {
                    service.read_knowledge(&run, mode, &id).map(Output::read)
                })
                .await
                .map_err(|_| "knowledge_read_unavailable".to_owned())?
            }
        },
    )
}

fn save_capability(
    host: Arc<dyn KnowledgeToolHost>,
    run: String,
    mode: RunScopeMode,
) -> Capability {
    Capability::new(
        Spec {
            name: TOOL_SAVE.into(),
            description: "Save or update a reusable project fact, decision, or background note in the knowledge base. Defaults to the current run's scope (personal in workshop chat, colony in colony tasks). Never silently overwrites user-maintained manual knowledge.".into(),
            parameters: json!({
                "type": "object",
                "additionalProperties": false,
                "required": ["title", "text"],
                "properties": {
                    "id": {"type": "string", "maxLength": 128, "description": "Optional existing knowledge id to update."},
                    "title": {"type": "string", "maxLength": 512},
                    "text": {"type": "string", "maxLength": 8192},
                    "scope": {"type": "string", "enum": ["personal", "colony"]},
                    "aliases": {"type": "array", "items": {"type": "string", "maxLength": 64}, "maxItems": 6}
                }
            }),
            mutates: true,
            parallel_safe: false,
        },
        move |arguments, _| {
            let service = host.clone();
            let run = run.clone();
            async move {
                let id = arguments["id"].as_str().map(str::to_owned);
                let title = arguments["title"]
                    .as_str()
                    .ok_or_else(|| "invalid_knowledge_title".to_owned())?
                    .to_owned();
                let text = arguments["text"]
                    .as_str()
                    .ok_or_else(|| "invalid_knowledge_text".to_owned())?
                    .to_owned();
                let scope = arguments["scope"]
                    .as_str()
                    .and_then(RecordScope::parse);
                let aliases = arguments["aliases"]
                    .as_array()
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|v| v.as_str().map(str::to_owned))
                            .collect()
                    })
                    .unwrap_or_default();
                tokio::task::spawn_blocking(move || {
                    service
                        .save_knowledge(
                            &run,
                            mode,
                            KnowledgeSaveInput {
                                id: id.as_deref(),
                                title: &title,
                                text: &text,
                                scope,
                                aliases,
                            },
                        )
                        .map(Output::write)
                })
                .await
                .map_err(|_| "knowledge_save_unavailable".to_owned())?
            }
        },
    )
}

pub fn plugin(
    host: Arc<dyn KnowledgeToolHost>,
    run: impl Into<String>,
    mode: RunScopeMode,
) -> StaticPlugin {
    let run = run.into();
    StaticPlugin::new(
        PluginManifest::new(PLUGIN_ID, "2.0.0", PluginKind::Tool),
        vec![
            search_capability(host.clone(), run.clone(), mode),
            read_capability(host.clone(), run.clone(), mode),
            save_capability(host, run, mode),
        ],
    )
}

pub fn guidance(
    host: &dyn KnowledgeToolHost,
    external: bool,
    template: &str,
) -> Result<String> {
    let folders = host.folders()?;
    let mut out = String::from(
        "\nKnowledge policy: Proactively call knowledge.search (and knowledge.read for full text) before answering project, architecture, documentation, or local workspace questions. Proactively call knowledge.save when durable project facts, architecture decisions, or reusable conclusions are established.",
    );
    if !folders.is_empty() {
        let action = if external {
            "Use your permitted file and command tools with the verified directory."
        } else {
            "For broad discovery, narrow candidates with knowledge.search (source='files') first. For unindexed markers use file.find with exact_name and a shallow max_depth, expanding only as needed. Pass the absolute directory as workdir on EACH relevant tool call and use paths relative to it. Omit workdir for device workspace files and task attachments. In commands, ANT3_WORKSPACE points to the live device workspace. A new call does not inherit a previous working directory."
        };
        out.push('\n');
        out.push_str(
            &template
                .replace("{folders}", &folder_page(host, 0)?.to_string())
                .replace("{tool}", TOOL_NAME)
                .replace("{action}", action),
        );
    }
    Ok(out)
}
