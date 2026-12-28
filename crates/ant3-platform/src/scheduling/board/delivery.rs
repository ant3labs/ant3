//! The publication index is shared by workers, the delivery view and frozen audits.
use super::*;

pub(crate) const MAX_FILES: usize = 64;

/// A continuation reuses the root ID but advances created_at. A revision keeps
fn manifest_rows(rows: Vec<ant3_storage::repositories::delivery::ManifestRow>) -> Vec<Value> {
    rows.into_iter()
        .map(|(id, name, bytes, digest, source_run, priority)| {
            json!({
                "id":id,"name":name,"bytes":bytes,"digest":digest,"source_run_id":source_run,
                "role":(["current","contribution","previous"].get(priority).unwrap_or(&"previous")),
                "url":format!("ant3-artifact:{id}")
            })
        })
        .collect()
}

fn index_from_files(mut files: Vec<Value>, mut truncated: bool) -> Value {
    let mut entries = vec![];
    let mut remaining = 6144;
    for file in files.drain(..) {
        let item = json!({"id":file["id"],"name":file["name"],"role":file["role"]});
        let bytes = item.to_string().len() + 1;
        if bytes > remaining {
            truncated = true;
            break;
        }
        remaining -= bytes;
        entries.push(item);
    }
    json!({"files":entries,"truncated":truncated})
}

pub(super) fn prior_workspaces_storage(
    store: &Store,
    task: &str,
    before: i64,
) -> PResult<Vec<Value>> {
    let rows = store.database().prior_publication_rows(task, before)?;
    let mut result = Vec::new();
    let mut remaining = 6144;
    let mut current_run = None;
    let mut current_instance = String::new();
    let mut files = Vec::new();
    for (run, instance, id, name, path) in rows {
        if current_run.as_deref() != Some(run.as_str()) {
            if let Some(run) = current_run.take()
                && !files.is_empty()
            {
                result.push(json!({"source_workspace":current_instance,"run_id":run,"files":std::mem::take(&mut files)}));
            }
            current_run = Some(run);
            current_instance = instance;
        }
        let file = json!({"artifact_id":id,"name":name,"source_path":path});
        let size = file.to_string().len();
        if size <= remaining {
            remaining -= size;
            files.push(file);
        }
    }
    if let Some(run) = current_run
        && !files.is_empty()
    {
        result.push(json!({"source_workspace":current_instance,"run_id":run,"files":files}));
    }
    Ok(result)
}

pub(super) fn index_storage(store: &Store, task: &str) -> PResult<Value> {
    let files = store.database().manifest_rows(task, MAX_FILES + 1)?;
    let truncated = files.len() > MAX_FILES;
    let files = files
        .into_iter()
        .take(MAX_FILES)
        .map(|(id, name, bytes, digest, source_run, priority)| {
            json!({
                "id":id,"name":name,"bytes":bytes,"digest":digest,"source_run_id":source_run,
                "role":(["current","contribution","previous"].get(priority).unwrap_or(&"previous")),
                "url":format!("ant3-artifact:{id}")
            })
        })
        .collect();
    Ok(index_from_files(files, truncated))
}

pub(super) fn brief_storage(store: &Store, task: &str) -> PResult<Value> {
    let mut children = Vec::new();
    let mut remaining = 8192;
    let mut truncated = false;
    for row in store.database().brief_rows(task)? {
        let full = row
            .answer
            .as_ref()
            .is_some_and(|s| s.chars().count() <= 400);
        let mut item = json!({"task_id":row.id,"title":row.title,"state":row.state,
            "error":row.error,"required_for_parent":row.required,
            "complete_answer":full,"answer":row.answer.unwrap_or_default()});
        if let Some(label) = row.label {
            item["source_label"] = json!(label);
            item["source"] = json!(row.source);
            if let Some(facts) = row.runtime {
                item["runtime_sample"] = serde_json::from_str(&facts).unwrap_or_default();
            }
        }
        let size = item.to_string().len() + 1;
        if size > remaining || children.len() == 16 {
            truncated = true;
            break;
        }
        remaining -= size;
        children.push(item);
    }
    Ok(
        json!({"latest_children":children,"more_children":truncated,"publications":index_storage(store,task)?}),
    )
}

pub(super) fn partial_report(
    store: &Store,
    task: &Value,
    report: &Value,
    opportunities: &[Value],
) -> PResult<Option<Value>> {
    let task_id = task["id"].as_str().unwrap_or_default();
    let handoff = brief_storage(store, task_id)?;
    let mut children = handoff["latest_children"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    for item in opportunities
        .iter()
        .filter(|item| item["state"] == "completed")
    {
        if children.len() >= 16 {
            break;
        }
        let Some(id) = item["task_id"].as_str() else {
            continue;
        };
        if children.iter().any(|child| child["task_id"] == id) {
            continue;
        }
        if let Some(child) = store.database().board_task_base(id)? {
            let answer = child["result"]["output"].as_str().unwrap_or_default();
            let excerpt: String = answer.chars().take(400).collect();
            children.push(
                json!({"task_id":id,"title":item["title"],"state":item["state"],
                "answer":excerpt,"complete_answer":excerpt.len()==answer.len()}),
            );
        }
    }
    let mut output = String::from("Partial results · some work could not be completed");
    let mut has_evidence = false;
    if let Some(draft) = report["output"]
        .as_str()
        .filter(|draft| !draft.trim().is_empty() && report["partial_delivery"].is_null())
        .or_else(|| report["metadata"]["interrupted_model_draft"].as_str())
    {
        has_evidence = true;
        output.push_str(&format!("\n\nDraft at interruption\n{draft}"));
    }
    for child in &children {
        let title = child["title"].as_str().unwrap_or_default();
        if child["state"] == "completed" {
            has_evidence = true;
            let answer = child["answer"].as_str().unwrap_or_default();
            output.push_str(&format!("\n\n{title}\n{answer}"));
        } else if let Some(error) = child["error"].as_str() {
            output.push_str(&format!("\n\nUnfinished · {title} ({error})"));
        }
    }
    let mut retained_notes = Vec::new();
    let notes = task["notes"].as_array().map(Vec::as_slice).unwrap_or_default();
    let omitted_notes = notes.len().saturating_sub(8);
    for note in notes.iter().take(8) {
        if let Some(body) = note["body"].as_str() {
            has_evidence = true;
            let excerpt: String = body.chars().take(400).collect();
            output.push_str(&format!("\n\n{excerpt}"));
            retained_notes
                .push(json!({"key":note["key"],"revision":note["revision"],"excerpt":excerpt}));
        }
    }
    if omitted_notes > 0 {
        output.push_str(&format!("\n\n[{omitted_notes} more shared notes omitted]"));
    }
    let mut files = Vec::new();
    for file in handoff["publications"]["files"]
        .as_array()
        .into_iter()
        .flatten()
    {
        if file["role"] != "previous" {
            files.push(file.clone());
        }
    }
    if !files.is_empty() {
        has_evidence = true;
    }
    if !has_evidence {
        return Ok(None);
    }
    let mut partial = report.clone();
    partial["output"] = json!(output);
    partial["partial_delivery"] = json!({
        "children":children,"opportunities":opportunities,
        "notes":retained_notes,"omitted_notes":omitted_notes,"files":files,
    });
    Ok(Some(partial))
}

pub(crate) fn preflight(store: &Store, run: &str, mut receipt: Value) -> PResult<Value> {
    if let Some(refs) = receipt.get("source_refs") {
        let refs: Vec<String> = serde_json::from_value(refs.clone())?;
        receipt["sources"] = json!(store.resolve_source_refs(run, &refs)?);
    }
    let preflight = store.database().delivery_preflight(run)?;
    let mut files = manifest_rows(preflight.manifest);
    let truncated = files.len() > MAX_FILES;
    files.truncate(MAX_FILES);
    let files = index_from_files(files, truncated);
    let mut coverage_rows = preflight.coverage;
    let ledger = crate::core_host::workshop::coverage::summary(std::mem::take(&mut coverage_rows));
    receipt["preflight"] = json!({
        "children":preflight.total_children,
        "unresolved_children":preflight.missing_children,
        "untrusted_publications":files,
    });
    if !ledger["areas"].as_array().unwrap().is_empty() {
        receipt["preflight"]["coverage"] = coverage::compact(&ledger);
        if !ledger["unresolved"].as_array().unwrap().is_empty() {
            receipt.as_object_mut().unwrap().remove("kind");
            receipt["next_action"] = json!(
                "Assess unresolved areas before delivery. If waiting on active peers, yield a checkpoint."
            );
        }
    }
    Ok(receipt)
}
