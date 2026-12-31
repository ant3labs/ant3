//! Atomic persistence for a continuation without reply routing or attachments.

use crate::{PResult, fault};
use rusqlite::Transaction;
use serde_json::{Value, json};

pub struct ContinueBoardTaskCommand<'a> {
    pub key: &'a str,
    pub fingerprint: &'a str,
    pub task: &'a str,
    pub title: &'a str,
    pub instructions: &'a str,
    pub acceptance: &'a str,
    pub context: Option<&'a str>,
    pub route: Option<crate::repositories::board_publish::RoutePublication<'a>>,
    pub attachments: &'a [crate::repositories::board_publish::InlineAttachment<'a>],
    pub max_attachments: usize,
    pub max_attachment_bytes: usize,
    pub previous: &'a Value,
    pub at: i64,
    pub max_active_roots: usize,
    pub max_agents_per_root: usize,
    pub recent_reviews: usize,
    pub notes_limit: usize,
}

fn receipt(
    tx: &Transaction<'_>,
    task: &str,
    recent_reviews: usize,
    notes_limit: usize,
) -> PResult<Value> {
    let mut value =
        crate::repositories::board_view::task_view(tx, task, recent_reviews, notes_limit)?;
    value["review_state"] = Value::Null;
    value["verification"] = Value::Null;
    value["trace"] = Value::Null;
    value["can_continue"] = json!(false);
    if let Some(items) = value["_energy"].as_array()
        && items.len() == 4
    {
        let budget = items[0].as_i64().unwrap_or_default();
        let reserved = items[1].as_i64().unwrap_or_default();
        let spent = items[2].as_i64().unwrap_or_default();
        let refunded = items[3].as_i64().unwrap_or_default();
        value["energy"] = json!({"budget":budget,"spent":spent,"refunded":refunded,"available":budget+refunded-spent-reserved});
    }
    if let Some(object) = value.as_object_mut() {
        object.remove("_schedule");
        object.remove("_run_control");
        object.remove("_run_wait");
        object.remove("_review_results");
        object.remove("_manifest");
        object.remove("_energy");
        object.remove("_trace");
    }
    Ok(value)
}

fn continue_task(tx: &Transaction<'_>, command: &ContinueBoardTaskCommand<'_>) -> PResult<Value> {
    if let Some(value) = crate::repositories::board_transitions::replay(
        tx,
        "publish",
        command.key,
        command.fingerprint,
    )? {
        return Ok(value);
    }
    crate::repositories::plugin_state::require_enabled(tx)?;
    let previous = crate::repositories::board::task_base(tx, command.task)?
        .ok_or_else(|| fault(404, "board_task_not_found"))?;
    if previous["root_id"] != command.task
        || !matches!(
            previous["state"].as_str(),
            Some("completed" | "failed" | "cancelled" | "interrupted" | "blocked")
        )
    {
        return Err(fault(409, "board_task_not_finished"));
    }
    if crate::repositories::board::active_root_count(tx)? >= command.max_active_roots {
        return Err(fault(409, "board_root_limit"));
    }
    let (attachment_count, attachment_bytes) =
        crate::registry::board::attachment_usage(tx, command.task)?;
    let new_bytes = command
        .attachments
        .iter()
        .map(|file| file.content.len())
        .sum::<usize>();
    if attachment_count + command.attachments.len() > command.max_attachments
        || attachment_bytes + new_bytes > command.max_attachment_bytes
    {
        return Err(fault(413, "task_attachments_limit"));
    }
    if !command.attachments.is_empty() {
        let records = command
            .attachments
            .iter()
            .map(|file| crate::registry::board::AttachmentRecord {
                name: file.name,
                media_type: file.media_type,
                content: file.content,
            })
            .collect::<Vec<_>>();
        crate::registry::board::insert_attachments(tx, command.task, attachment_count, &records)?;
    }
    crate::repositories::board_titles::delete_title_job(tx, command.task)?;
    crate::repositories::board::reset_for_continuation(
        tx,
        command.task,
        command.title,
        command.instructions,
        command.acceptance,
        command.at,
    )?;
    crate::repositories::schedules::clear_conversation_context(tx, command.task)?;
    if let Some(context) = command.context {
        crate::repositories::conversation::save_context(tx, command.task, context)?;
    }
    if let Some(route) = &command.route {
        match crate::repositories::board_provision::provision_in_tx(
            tx,
            &crate::repositories::board_provision::ProvisionBoardTaskCommand {
                task: command.task,
                expected_created_at: command.at,
                preset_name: route.name,
                preset_version: route.version,
                reason: route.reason,
                snapshot: route.snapshot,
                prompt: route.prompt,
                max_workers: route.max_workers,
                max_agents_per_root: route.max_agents_per_root,
                max_instances: route.max_instances,
                at: command.at,
                routing: None,
            },
        ) {
            Ok(_) => {}
            Err(error)
                if matches!(
                    error.1.as_str(),
                    "ant_pool_busy"
                        | "board_worker_capacity"
                        | "board_root_worker_capacity"
                        | "instance_quota_exceeded"
                ) => {}
            Err(error) => return Err(error),
        }
    }
    let previous_input_seq = crate::repositories::board::previous_input_seq(tx, command.task)?;
    crate::repositories::events::append_tx(
        tx,
        "task.input_received",
        command.task,
        &json!({
            "mode":"continuation",
            "text":command.instructions,
            "previous_input_seq":previous_input_seq,
            "previous_title":command.previous["title"],
            "previous_request":command.previous["instructions"],
            "previous_created_at":command.previous["created_at"],
            "previous_output":command.previous["result"]["output"],
            "previous_run_id":command.previous["run_id"],
            "previous_summary":command.previous["result"]["summary"],
            "previous_is_document":command.previous["result"]["is_document"],
            "previous_review":command.previous["review_state"],
            "previous_finished_at":command.previous["finished_at"],
            "attachment_start":command.previous["attachments"].as_array().map_or(0, Vec::len),
            "attachment_count":command.attachments.len()
        }),
        command.at,
    )?;
    let response = receipt(
        tx,
        command.task,
        command.recent_reviews,
        command.notes_limit,
    )?;
    crate::repositories::board_transitions::receipt(
        tx,
        "publish",
        command.key,
        command.fingerprint,
        response,
    )
}

impl crate::Database {
    pub fn continue_board_task(&self, command: ContinueBoardTaskCommand<'_>) -> PResult<Value> {
        self.immediate_transaction(|tx| continue_task(tx, &command))
    }
}
