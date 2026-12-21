//! Board read models used by the scheduler.

use crate::{Database, PResult};
use rusqlite::params;
use serde_json::Value;

impl Database {
    pub fn pending_root_tasks(
        &self,
        self_select: bool,
        now: i64,
        preset_name: &str,
        preset_version: &str,
    ) -> PResult<Vec<String>> {
        let connection = self.lock()?;
        let mut statement = connection.prepare(
            "SELECT id FROM board_tasks
             WHERE parent_id IS NULL AND state='pending'
               AND (collaboration=0 OR NOT ?)
               AND route_state='unassigned' AND result IS NULL
               AND energy_budget+energy_refunded-energy_spent-energy_reserved>0
               AND (routing_retry_at IS NULL OR routing_retry_at<=?)
               AND EXISTS (SELECT 1 FROM presets
                           WHERE name=? AND version=? AND retired=0)
             ORDER BY created_at,rowid LIMIT 8",
        )?;
        Ok(statement
            .query_map(
                params![self_select, now, preset_name, preset_version],
                |row| row.get(0),
            )?
            .collect::<Result<Vec<_>, _>>()?)
    }

    pub fn preset_available(&self, name: &str, version: &str) -> PResult<bool> {
        let connection = self.lock()?;
        Ok(connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM presets WHERE name=? AND version=? AND retired=0)",
            params![name, version],
            |row| row.get(0),
        )?)
    }

    pub fn active_board_members(&self, root: &str) -> PResult<usize> {
        let connection = self.lock()?;
        Ok(connection.query_row(
            "SELECT count(*) FROM board_members a JOIN runs r ON r.id=a.run_id
             WHERE a.root_id=? AND r.state IN ('queued','running','waiting')",
            [root],
            |row| row.get(0),
        )?)
    }

    pub fn board_routing_status(&self) -> PResult<Vec<Value>> {
        let connection = self.lock()?;
        let mut statement = connection.prepare(
            "SELECT json_object('task_id',id,'attempts',routing_attempts,
                'retry_at',routing_retry_at,'state',routing_state,
                'error',routing_error,'model',json(routing_model))
             FROM board_tasks WHERE routing_order IS NOT NULL
             ORDER BY routing_order DESC LIMIT 200",
        )?;
        statement
            .query_map([], |row| row.get::<_, String>(0))?
            .map(|row| Ok(serde_json::from_str(&row?)?))
            .collect()
    }
}
