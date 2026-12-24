//! Atomic Board task split commands.

use crate::{PResult, fault};
use serde_json::{Value, json};

pub struct SplitChild {
    pub id: String,
    pub title: String,
    pub instructions: String,
    pub acceptance: String,
    pub required_for_parent: bool,
    pub required_tools: Option<Vec<String>>,
    pub portable: bool,
    pub source: Option<String>,
}

pub struct SplitBoardTaskCommand {
    pub parent: String,
    pub root: String,
    pub source_run: String,
    pub depth: usize,
    pub children: Vec<SplitChild>,
    pub scope: String,
    pub key: String,
    pub fingerprint: String,
    pub local_source: Option<String>,
    pub at: i64,
}

impl crate::Database {
    pub fn split_board_task(&self, command: SplitBoardTaskCommand) -> PResult<Value> {
        self.immediate_transaction(|tx| {
            if let Some(value) = crate::repositories::board_transitions::replay(
                tx,
                &command.scope,
                &command.key,
                &command.fingerprint,
            )? {
                return Ok(value);
            }
            let mut task_ids = Vec::with_capacity(command.children.len());
            for child in &command.children {
                crate::repositories::board_transitions::insert_task(
                    tx,
                    crate::repositories::board_transitions::TaskInsert {
                        id: &child.id,
                        root: &command.root,
                        parent: Some(&command.parent),
                        title: &child.title,
                        instructions: &child.instructions,
                        acceptance: &child.acceptance,
                        depth: command.depth,
                        source: Some(&command.source_run),
                        state: "staged",
                        created_at: command.at,
                    },
                )?;
                if !child.required_for_parent {
                    tx.execute(
                        "UPDATE board_tasks SET required_for_parent=0 WHERE id=?",
                        [&child.id],
                    )?;
                }
                if let Some(required) = &child.required_tools {
                    crate::repositories::board::set_required_tools(tx, &child.id, required)?;
                }
                if child.portable {
                    crate::repositories::board::insert_portable_task(tx, &child.id)?;
                }
                if let Some(source) = &child.source
                    && crate::repositories::board::insert_evidence_sources(
                        tx, &child.id, source, command.at,
                    )? == 0
                {
                    return Err(fault(409, "evidence_source_unavailable"));
                }
                task_ids.push(child.id.clone());
            }
            let mut response = json!({
                "parent_id": command.parent,
                "task_ids": task_ids,
                "state": "staged",
                "effective": "after_source_run_succeeds"
            });
            if let Some(device) = command.local_source {
                response["local_source"] = json!(device);
            }
            crate::repositories::events::append_tx(
                tx,
                "board.task_split",
                &command.parent,
                &response,
                command.at,
            )?;
            crate::repositories::board_transitions::receipt(
                tx,
                &command.scope,
                &command.key,
                &command.fingerprint,
                response,
            )
        })
    }
}
