//! Atomic persistence for the ordinary user-created root Board task.

use crate::{PResult, fault};
use rusqlite::Transaction;
use serde_json::{Value, json};

pub struct PublishSimpleBoardTaskCommand<'a> {
    pub key: &'a str,
    pub fingerprint: &'a str,
    pub id: &'a str,
    pub title: &'a str,
    pub instructions: &'a str,
    pub acceptance: &'a str,
    pub state: &'a str,
    pub collaboration: bool,
    pub review_level: &'a str,
    pub verification: Option<&'a str>,
    pub energy_budget: i64,
    pub automatic_title: bool,
    pub preserved: Option<PreservedPublication<'a>>,
    pub participation: Option<ParticipationPublication<'a>>,
    pub lineage: Option<LineagePublication<'a>>,
    pub inline_attachments: &'a [InlineAttachment<'a>],
    pub context: Option<&'a str>,
    pub workshop_run: Option<&'a str>,
    pub workshop_background: bool,
    pub route: Option<RoutePublication<'a>>,
    pub max_attachments: usize,
    pub max_attachment_bytes: usize,
    pub max_active_roots: usize,
    pub at: i64,
}

pub struct PreservedPublication<'a> {
    pub workshop: &'a str,
    pub artifact: &'a str,
    pub digest: &'a str,
    pub name: &'a str,
    pub media_type: &'a str,
}

pub struct ParticipationPublication<'a> {
    pub workshop: &'a str,
    pub device: &'a str,
    pub root: Option<&'a str>,
    pub members_json: &'a str,
    pub input_json: &'a str,
    pub available_until: i64,
}

pub struct LineagePublication<'a> {
    pub agent: &'a str,
    pub run: &'a str,
}

pub struct InlineAttachment<'a> {
    pub name: &'a str,
    pub media_type: &'a str,
    pub content: &'a [u8],
}

pub struct RoutePublication<'a> {
    pub name: &'a str,
    pub version: &'a str,
    pub snapshot: &'a str,
    pub prompt: &'a str,
    pub reason: &'a str,
    pub max_workers: usize,
    pub max_agents_per_root: usize,
    pub max_instances: usize,
}

fn task_receipt(
    tx: &Transaction<'_>,
    task: &str,
    collaboration: bool,
    energy_budget: i64,
) -> PResult<Value> {
    let mut value = crate::repositories::board::task_base(tx, task)?
        .ok_or_else(|| fault(404, "board_task_not_found"))?;
    value["review_state"] = Value::Null;
    value["reviews"] = json!([]);
    value["verification"] = Value::Null;
    value["audits"] = json!([]);
    value["notes"] = json!([]);
    value["progress"] = Value::Null;
    value["can_continue"] = json!(false);
    value["trace"] = Value::Null;
    value["reuse_count"] = json!(0);
    let attachments = crate::registry::board::attachment_metadata(tx, task)?;
    if !attachments.is_empty() {
        value["attachments"] = json!(
            attachments
                .into_iter()
                .map(|(name, media_type, bytes)| {
                    json!({"name":name,"media_type":media_type,"bytes":bytes})
                })
                .collect::<Vec<_>>()
        );
    }
    value["energy"] = json!({
        "budget": energy_budget,
        "spent": 0,
        "refunded": 0,
        "available": energy_budget
    });
    if collaboration {
        value["workshop"] = crate::repositories::board_workshop::goal_view(tx, task)?;
    }
    Ok(value)
}

fn publish(tx: &Transaction<'_>, command: &PublishSimpleBoardTaskCommand<'_>) -> PResult<Value> {
    let workshop_turn = command.workshop_run.map(|run| {
        if command.workshop_background {
            crate::repositories::workshop::conversation::active_turn_seq(tx, run)
        } else {
            if !command.collaboration {
                return Err(fault(409, "verification_requires_collaboration"));
            }
            crate::repositories::workshop::conversation::confirmable_turn(tx, run)
        }
    }).transpose()?;
    let scope = if workshop_turn.is_some() && !command.workshop_background {
        "workshop_confirm"
    } else {
        "publish"
    };
    if let Some(value) = crate::repositories::board_transitions::replay(
        tx,
        scope,
        command.key,
        command.fingerprint,
    )? {
        return Ok(value);
    }
    crate::repositories::plugin_state::require_enabled(tx)?;
    if crate::repositories::board::active_root_count(tx)? >= command.max_active_roots {
        return Err(fault(409, "board_root_limit"));
    }
    crate::repositories::board_transitions::insert_task(
        tx,
        crate::repositories::board_transitions::TaskInsert {
            id: command.id,
            root: command.id,
            parent: None,
            title: command.title,
            instructions: command.instructions,
            acceptance: command.acceptance,
            depth: 0,
            source: None,
            state: command.state,
            created_at: command.at,
        },
    )?;
    if let Some(seq) = workshop_turn {
        crate::repositories::workshop::conversation::link_task(tx, command.id, seq)?;
    }
    crate::repositories::board_transitions::set_root_policy(
        tx,
        command.id,
        command.collaboration,
        command.review_level,
        command.verification,
    )?;
    crate::repositories::energy::init(tx, command.id, command.energy_budget)?;
    if let Some(file) = &command.preserved {
        crate::registry::board::insert_preserved_attachment(
            tx,
            crate::registry::board::PreservedAttachmentRecord {
                task: command.id,
                workshop: file.workshop,
                artifact: file.artifact,
                digest: file.digest,
                name: file.name,
                media_type: file.media_type,
                max_bytes: command.max_attachment_bytes,
            },
        )?;
    }
    if !command.inline_attachments.is_empty() {
        let (count, bytes) = crate::registry::board::attachment_usage(tx, command.id)?;
        let new_bytes = command
            .inline_attachments
            .iter()
            .map(|file| file.content.len())
            .sum::<usize>();
        if count + command.inline_attachments.len() > command.max_attachments
            || bytes + new_bytes > command.max_attachment_bytes
        {
            return Err(fault(413, "task_attachments_limit"));
        }
        let records = command
            .inline_attachments
            .iter()
            .map(|file| crate::registry::board::AttachmentRecord {
                name: file.name,
                media_type: file.media_type,
                content: file.content,
            })
            .collect::<Vec<_>>();
        crate::registry::board::insert_attachments(tx, command.id, count, &records)?;
    }
    if let Some(lineage) = &command.lineage {
        let participation = command
            .participation
            .as_ref()
            .ok_or_else(|| fault(409, "invalid_workshop_lineage"))?;
        crate::repositories::workshop::participation::insert_lineage(
            tx,
            participation.workshop,
            command.id,
            lineage.agent,
            lineage.run,
        )?;
    }
    if let Some(participation) = &command.participation {
        crate::repositories::workshop::participation::insert_participation(
            tx,
            participation.workshop,
            participation.root.unwrap_or(command.id),
            command.id,
            participation.device,
            participation.members_json,
            participation.input_json,
            participation.available_until,
        )?;
    }
    if let Some(context) = command.context {
        crate::repositories::conversation::save_context(tx, command.id, context)?;
    }
    if let Some(route) = &command.route {
        match crate::repositories::board_provision::provision_in_tx(
            tx,
            &crate::repositories::board_provision::ProvisionBoardTaskCommand {
                task: command.id,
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
    crate::repositories::events::append_tx(
        tx,
        "board.task_published",
        command.id,
        &json!({
            "root_id": command.id,
            "parent_id": null,
            "source_run_id": null,
            "state": command.state
        }),
        command.at,
    )?;
    if command.automatic_title {
        crate::repositories::board_titles::insert_title_job(tx, command.id, command.title)?;
    }
    let response = task_receipt(tx, command.id, command.collaboration, command.energy_budget)?;
    crate::repositories::board_transitions::receipt(
        tx,
        scope,
        command.key,
        command.fingerprint,
        response,
    )
}

impl crate::Database {
    pub fn publish_simple_board_task(
        &self,
        command: PublishSimpleBoardTaskCommand<'_>,
    ) -> PResult<Value> {
        self.immediate_transaction(|tx| publish(tx, &command))
    }
}
