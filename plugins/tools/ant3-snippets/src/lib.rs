//! Small workshop snippets plugin validating manifest-declared storage domains.
//!
//! All persistence goes through the host-injected [`StorageAccess`] port; this
//! crate never sees SQLite or another plugin's domain.
use ant3_plugin_api::Result;
use ant3_plugin_api::action::{ActionContext, ActionHandler};
use ant3_plugin_api::storage::{DomainQuery, StorageAccess};
use serde_json::{Map, Value, json};
use std::sync::Arc;

pub const PLUGIN_ID: &str = "ant3-snippets";
pub const DOMAIN: &str = "snippets";

const FIELDS: &[&str] = &["title", "body", "language", "pinned"];

pub fn action_handlers(
    storage: Arc<dyn StorageAccess>,
) -> Vec<(&'static str, Arc<dyn ActionHandler>)> {
    [
        ("snippet.create", SnippetAction::Create),
        ("snippet.update", SnippetAction::Update),
        ("snippet.delete", SnippetAction::Delete),
        ("snippet.query", SnippetAction::Query),
        ("snippet.import", SnippetAction::Import),
    ]
    .into_iter()
    .map(|(name, action)| {
        (
            name,
            Arc::new(SnippetHandler {
                storage: storage.clone(),
                action,
            }) as Arc<dyn ActionHandler>,
        )
    })
    .collect()
}

#[derive(Clone, Copy)]
enum SnippetAction {
    Create,
    Update,
    Delete,
    Query,
    Import,
}

struct SnippetHandler {
    storage: Arc<dyn StorageAccess>,
    action: SnippetAction,
}

#[async_trait::async_trait]
impl ActionHandler for SnippetHandler {
    async fn call(&self, context: ActionContext) -> Result<Value> {
        let input = context
            .input
            .as_object()
            .ok_or_else(|| "invalid_snippet_input".to_owned())?;
        let workshop = workshop_id(input)?;
        match self.action {
            SnippetAction::Create => create(&*self.storage, workshop, input),
            SnippetAction::Update => update(&*self.storage, workshop, input),
            SnippetAction::Delete => delete(&*self.storage, workshop, input),
            SnippetAction::Query => query(&*self.storage, workshop, input),
            SnippetAction::Import => import(&*self.storage, workshop, input),
        }
    }
}

fn workshop_id(input: &Map<String, Value>) -> Result<&str> {
    input
        .get("workshop_id")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| "invalid_snippet_input".to_owned())
}

fn check_keys(input: &Map<String, Value>, allowed: &[&str]) -> Result<()> {
    if input.keys().any(|key| !allowed.contains(&key.as_str())) {
        return Err("invalid_snippet_input".into());
    }
    Ok(())
}

fn values(input: &Map<String, Value>) -> Result<Map<String, Value>> {
    let mut values = Map::new();
    for field in FIELDS {
        if let Some(value) = input.get(*field) {
            values.insert((*field).to_owned(), value.clone());
        }
    }
    Ok(values)
}

fn optional_id(input: &Map<String, Value>) -> Result<Option<&str>> {
    match input.get("id") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(id)) if !id.is_empty() => Ok(Some(id.as_str())),
        _ => Err("invalid_snippet_input".into()),
    }
}

fn required_id(input: &Map<String, Value>) -> Result<&str> {
    optional_id(input)?.ok_or_else(|| "invalid_snippet_input".to_owned())
}

fn optional_revision(input: &Map<String, Value>) -> Result<Option<u64>> {
    match input.get("expected_revision") {
        None | Some(Value::Null) => Ok(None),
        Some(value) => value
            .as_u64()
            .map(Some)
            .ok_or_else(|| "invalid_snippet_input".to_owned()),
    }
}

fn serialize_record(record: &ant3_plugin_api::storage::DomainRecord) -> Result<Value> {
    serde_json::to_value(record).map_err(|_| "snippet_serialize_failed".into())
}

fn create(
    storage: &dyn StorageAccess,
    workshop: &str,
    input: &Map<String, Value>,
) -> Result<Value> {
    check_keys(
        input,
        &["workshop_id", "id", "title", "body", "language", "pinned"],
    )?;
    let record = storage.create(DOMAIN, Some(workshop), optional_id(input)?, values(input)?)?;
    serialize_record(&record)
}

fn update(
    storage: &dyn StorageAccess,
    workshop: &str,
    input: &Map<String, Value>,
) -> Result<Value> {
    check_keys(
        input,
        &[
            "workshop_id",
            "id",
            "expected_revision",
            "title",
            "body",
            "language",
            "pinned",
        ],
    )?;
    let record = storage.update(
        DOMAIN,
        Some(workshop),
        required_id(input)?,
        optional_revision(input)?,
        values(input)?,
    )?;
    serialize_record(&record)
}

fn delete(
    storage: &dyn StorageAccess,
    workshop: &str,
    input: &Map<String, Value>,
) -> Result<Value> {
    check_keys(input, &["workshop_id", "id", "expected_revision"])?;
    let record = storage.delete(
        DOMAIN,
        Some(workshop),
        required_id(input)?,
        optional_revision(input)?,
    )?;
    Ok(json!({"deleted": true, "record": record}))
}

fn query(storage: &dyn StorageAccess, workshop: &str, input: &Map<String, Value>) -> Result<Value> {
    check_keys(input, &["workshop_id", "query"])?;
    let query = match input.get("query") {
        None | Some(Value::Null) => DomainQuery::default(),
        Some(value) => serde_json::from_value::<DomainQuery>(value.clone())
            .map_err(|_| "invalid_snippet_query".to_owned())?,
    };
    let page = storage.query(DOMAIN, Some(workshop), &query)?;
    serde_json::to_value(page).map_err(|_| "snippet_serialize_failed".into())
}

fn import(
    storage: &dyn StorageAccess,
    workshop: &str,
    input: &Map<String, Value>,
) -> Result<Value> {
    check_keys(input, &["workshop_id", "items"])?;
    let items = input
        .get("items")
        .and_then(Value::as_array)
        .filter(|items| (1..=100).contains(&items.len()))
        .ok_or_else(|| "invalid_snippet_input".to_owned())?;
    let mut prepared = Vec::with_capacity(items.len());
    for item in items {
        let object = item
            .as_object()
            .ok_or_else(|| "invalid_snippet_input".to_owned())?;
        check_keys(object, &["id", "title", "body", "language", "pinned"])?;
        prepared.push((optional_id(object)?.map(str::to_owned), values(object)?));
    }
    let mut created = Vec::with_capacity(prepared.len());
    storage.transaction(&mut |tx| {
        for (id, values) in &prepared {
            let record = tx.create(DOMAIN, Some(workshop), id.as_deref(), values.clone())?;
            created.push(record);
        }
        Ok(())
    })?;
    Ok(json!({"records": created}))
}
