//! Atomic Board task claim commands.

use crate::{PResult, fault};
use rusqlite::params;
use serde_json::json;

pub struct ClaimBoardTaskCommand<'a> {
    pub task: &'a str,
    pub run: &'a str,
    pub instance: &'a str,
    pub self_selected: bool,
    pub at: i64,
}

impl crate::Database {
    pub fn claim_board_task(&self, command: ClaimBoardTaskCommand<'_>) -> PResult<()> {
        self.immediate_transaction(|tx| {
            if !command.self_selected {
                let changed = tx.execute(
                    "UPDATE board_tasks SET state='running',instance_id=?,run_id=?
                     WHERE id=? AND state='pending' AND route_state='provisioned'",
                    params![command.instance, command.run, command.task],
                )?;
                if changed != 1 {
                    return Err(fault(409, "board_task_already_claimed"));
                }
            }
            let changed = tx.execute(
                "UPDATE board_members SET claimed_task_id=? WHERE run_id=?",
                params![command.task, command.run],
            )?;
            if changed != 1 {
                return Err(fault(409, "board_run_not_authorized"));
            }
            let mut body = json!({
                "instance_id": command.instance,
                "run_id": command.run
            });
            if command.self_selected {
                body["self_selected"] = json!(true);
            }
            crate::repositories::events::append_tx(
                tx,
                "board.task_claimed",
                command.task,
                &body,
                command.at,
            )
        })
    }
}
