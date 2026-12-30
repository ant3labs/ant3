//! Transactional aggregate read model for a Board task.

use crate::{PResult, now};
use rusqlite::Transaction;
use serde_json::{Value, json};

fn review_results(tx: &Transaction<'_>, task: &str) -> PResult<Vec<Value>> {
    let mut statement = tx.prepare(
        "SELECT id,review_result FROM runs WHERE review_task_id=? AND review_result IS NOT NULL ORDER BY review_created_at DESC,review_order DESC",
    )?;
    statement
        .query_map([task], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?
        .map(|row| {
            let (run, body) = row?;
            Ok(json!({"run_id":run,"result":serde_json::from_str::<Value>(&body)?}))
        })
        .collect()
}

fn attachment_metadata(tx: &Transaction<'_>, task: &str) -> PResult<Vec<Value>> {
    Ok(crate::registry::board::attachment_metadata(tx, task)?
        .into_iter()
        .map(|(name, media_type, bytes)| json!({"name":name,"media_type":media_type,"bytes":bytes}))
        .collect())
}

fn manifest(tx: &Transaction<'_>, task: &str) -> PResult<Vec<Value>> {
    Ok(crate::repositories::delivery::manifest_rows(tx, task, 65)?
        .into_iter()
        .map(|(id, name, bytes, digest, source_run, priority)| {
            let role = ["current", "contribution", "previous"]
                .get(priority)
                .unwrap_or(&"previous");
            json!({
                "id":id,
                "name":name,
                "bytes":bytes,
                "digest":digest,
                "source_run_id":source_run,
                "role":role,
                "url":format!("ant3-artifact:{id}")
            })
        })
        .collect())
}

pub fn task_view(
    tx: &Transaction<'_>,
    id: &str,
    review_limit: usize,
    notes_limit: usize,
) -> PResult<Value> {
    let mut value = crate::repositories::board::task_base(tx, id)?
        .ok_or_else(|| crate::fault(404, "board_task_not_found"))?;
    let root = value["root_id"].as_str().unwrap_or_default().to_owned();
    let run = value["run_id"].as_str().map(str::to_owned);
    let required = crate::repositories::board::task_tools(tx, id)?;
    if !required.is_empty() {
        value["required_tools"] = json!(required);
    }
    value["_schedule"] = json!({
        "projection":crate::repositories::schedules::schedule_projection(tx, id).ok(),
        "fire":crate::repositories::schedules::schedule_fire_record(tx, id)?,
    });
    if value["parent_id"].is_null() {
        let (members, done, total) = crate::repositories::board::colony_progress(
            tx,
            id,
            value["created_at"].as_i64().unwrap_or_default(),
        )?;
        if total > 0 {
            value["colony_progress"] = json!({"ants":members,"completed":done,"total":total});
        }
        let active_direct: bool = tx.query_row(
            "SELECT EXISTS(
                SELECT 1
                FROM events e
                JOIN runs r ON r.id = e.ledger_run_id
                WHERE e.kind = 'task.input_received'
                  AND e.ledger_root_id = ?1
                  AND json_extract(e.body, '$.mode') = 'direct'
                  AND r.state IN ('queued', 'running', 'waiting')
            )",
            [id],
            |row| row.get(0),
        )?;
        if active_direct {
            value["active_ant_conversations"] = json!(true);
        }
    }
    if let Some(run) = run.as_deref() {
        value["_run_control"] = json!(crate::repositories::board::run_control(tx, run)?);
        value["_run_wait"] = crate::repositories::board::run_wait(tx, run)?.unwrap_or(Value::Null);
    }
    if matches!(
        value["state"].as_str(),
        Some("pending" | "running" | "waiting")
    ) {
        value["can_continue"] = json!(crate::repositories::board::can_continue(tx, &root)?);
        let mut questions = crate::repositories::board::pending_questions(tx, &root, id, now())?;
        questions.extend(crate::repositories::board::pending_approvals(
            tx,
            &root,
            id,
            now(),
        )?);
        if !questions.is_empty() {
            value["questions"] = json!(questions);
        }
    }
    let attachments = attachment_metadata(tx, id)?;
    if !attachments.is_empty() {
        value["attachments"] = json!(attachments);
    }
    value["progress"] =
        crate::repositories::board::progress(tx, id, run.as_deref())?.unwrap_or(Value::Null);
    let reviews = crate::repositories::board::reviews(tx, id, review_limit)?;
    value["reviews"] = json!(reviews);
    value["_review_results"] = json!(review_results(tx, id)?);
    value["verification"] =
        crate::repositories::board::verification(tx, id)?.unwrap_or(Value::Null);
    value["audits"] = json!(
        crate::repositories::audit::ids_for_task(tx, id)?
            .into_iter()
            .map(|audit| crate::repositories::audit::detail(tx, &audit))
            .collect::<PResult<Vec<_>>>()?
    );
    if let Some(run) = run.as_deref()
        && let Some(profile) = crate::repositories::board::execution_profile(tx, run)?
    {
        value["execution_profile"] = profile;
    }
    value["_manifest"] = json!(manifest(tx, id)?);
    value["notes"] = if value["parent_id"].is_null() {
        json!(crate::repositories::board::notes(tx, id, notes_limit)?)
    } else {
        json!([])
    };
    value["_energy"] = json!(crate::repositories::board::energy(tx, id)?);
    value["_trace"] = json!(crate::repositories::traces::view(tx, &root, id)?);
    value["reuse_count"] = json!(crate::repositories::traces::reuse_count(tx, id)?);
    if value["collaboration"] == true
        && matches!(
            value["state"].as_str(),
            Some("pending" | "running" | "waiting")
        )
    {
        value["workshop"] = crate::repositories::board_workshop::goal_view(tx, &root)?;
    }
    Ok(value)
}

impl crate::Database {
    pub fn board_task_view(
        &self,
        task: &str,
        review_limit: usize,
        notes_limit: usize,
    ) -> PResult<Value> {
        self.read_transaction(|tx| task_view(tx, task, review_limit, notes_limit))
    }
}
