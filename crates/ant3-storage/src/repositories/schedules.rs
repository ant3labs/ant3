//! Storage-owned schedule tables and projections.
use crate::PResult;
use rusqlite::{OptionalExtension, Transaction, params};
use serde_json::json;

pub fn upsert_schedule(
    tx: &Transaction<'_>,
    task: &str,
    due: i64,
    interval: Option<i64>,
    publication: &str,
    calendar: Option<&str>,
) -> PResult<()> {
    tx.execute(
        "INSERT INTO board_schedules(task_id,due_at,interval_ms,publication) VALUES(?,?,?,?)
         ON CONFLICT(task_id) DO UPDATE SET due_at=excluded.due_at,interval_ms=excluded.interval_ms,publication=excluded.publication",
        params![task, due, interval, publication],
    )?;
    tx.execute(
        "INSERT INTO board_schedule_options(task_id,calendar) VALUES(?,?)
         ON CONFLICT(task_id) DO UPDATE SET calendar=excluded.calendar",
        params![task, calendar],
    )?;
    Ok(())
}

pub fn clear_file_watch(tx: &Transaction<'_>, task: &str) -> PResult<()> {
    tx.execute("DELETE FROM board_file_watches WHERE task_id=?", [task])?;
    Ok(())
}

pub fn folder_for_path(tx: &Transaction<'_>, path: &str) -> PResult<Option<String>> {
    let mut statement = tx.prepare("SELECT id,path FROM colony_environment_folders")?;
    for row in statement.query_map([], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
    })? {
        let (id, folder) = row?;
        if std::path::Path::new(path).starts_with(folder) {
            return Ok(Some(id));
        }
    }
    Ok(None)
}

pub fn insert_file_watch(
    tx: &Transaction<'_>,
    task: &str,
    folder: &str,
    path: &str,
    version: &str,
) -> PResult<()> {
    tx.execute(
        "INSERT INTO board_file_watches(task_id,folder_id,path,version) VALUES(?,?,?,?)",
        params![task, folder, path, version],
    )?;
    Ok(())
}

pub fn schedule_count(tx: &Transaction<'_>) -> PResult<usize> {
    Ok(tx.query_row("SELECT count(*) FROM board_schedules", [], |row| row.get(0))?)
}

pub struct CreateBoardSchedule<'a> {
    pub id: &'a str,
    pub title: &'a str,
    pub instructions: &'a str,
    pub acceptance: &'a str,
    pub collaboration: bool,
    pub review_level: &'a str,
    pub verification: Option<&'a str>,
    pub energy_budget: i64,
    pub due: i64,
    pub interval: Option<i64>,
    pub publication: &'a str,
    pub calendar: Option<&'a str>,
    pub file_folder: Option<&'a str>,
    pub file_path: Option<&'a str>,
    pub file_version: Option<&'a str>,
    pub reference_task: Option<&'a str>,
    pub recent_turns: usize,
    pub older_turns: usize,
    pub command_key: &'a str,
    pub fingerprint: &'a str,
    pub at: i64,
    pub max_schedules: usize,
    pub reminder: bool,
    pub source_run_id: Option<&'a str>,
}

pub struct DueScheduleAction {
    pub schedule_id: String,
    pub due_at: i64,
    pub next_due: Option<i64>,
    pub task_id: String,
    pub reminder: bool,
    pub publication: String,
    pub title: String,
    pub instructions: String,
    pub acceptance: String,
    pub collaboration: bool,
    pub review_level: String,
    pub verification: Option<String>,
    pub energy_budget: i64,
    pub reference_task: Option<String>,
    pub recent_turns: usize,
    pub older_turns: usize,
}

pub fn mark_scheduled(tx: &Transaction<'_>, task: &str) -> PResult<()> {
    tx.execute(
        "UPDATE board_tasks SET state='scheduled' WHERE id=?",
        [task],
    )?;
    Ok(())
}

pub fn schedule_timing(tx: &Transaction<'_>, task: &str) -> PResult<(i64, Option<i64>)> {
    Ok(tx.query_row(
        "SELECT due_at,interval_ms FROM board_schedules WHERE task_id=?",
        [task],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?)
}

pub fn schedule_publication(tx: &Transaction<'_>, task: &str) -> PResult<String> {
    Ok(tx.query_row(
        "SELECT publication FROM board_schedules WHERE task_id=?",
        [task],
        |row| row.get(0),
    )?)
}

pub struct UpdateScheduleFieldsCommand<'a> {
    pub scope: &'a str,
    pub key: &'a str,
    pub fingerprint: &'a str,
    pub task: &'a str,
    pub title: &'a str,
    pub instructions: &'a str,
    pub acceptance: &'a str,
    pub publication: &'a str,
    pub reminder: Option<bool>,
    pub at: i64,
}

pub struct UpdateScheduleRuleCommand<'a> {
    pub scope: &'a str,
    pub key: &'a str,
    pub fingerprint: &'a str,
    pub task: &'a str,
    pub title: &'a str,
    pub instructions: &'a str,
    pub acceptance: &'a str,
    pub publication: &'a str,
    pub due: i64,
    pub interval: Option<i64>,
    pub calendar: Option<&'a str>,
    pub file_folder: Option<&'a str>,
    pub file_path: Option<&'a str>,
    pub file_version: Option<&'a str>,
    pub context: Option<&'a str>,
    pub clear_context: bool,
    pub reminder: Option<bool>,
    pub at: i64,
}

pub struct UpdateScheduleInstructionsCommand<'a> {
    pub scope: &'a str,
    pub key: &'a str,
    pub fingerprint: &'a str,
    pub task: &'a str,
    pub title: &'a str,
    pub instructions: &'a str,
    pub acceptance: &'a str,
    pub publication: &'a str,
    pub context: Option<&'a str>,
    pub reminder: Option<bool>,
    pub at: i64,
}

pub fn set_schedule_publication(
    tx: &Transaction<'_>,
    task: &str,
    publication: &str,
) -> PResult<()> {
    tx.execute(
        "UPDATE board_schedules SET publication=? WHERE task_id=?",
        params![publication, task],
    )?;
    Ok(())
}

pub fn set_schedule_paused(tx: &Transaction<'_>, task: &str, paused: bool) -> PResult<()> {
    tx.execute("INSERT INTO board_schedule_options(task_id,paused) VALUES(?,?) ON CONFLICT(task_id) DO UPDATE SET paused=excluded.paused", params![task, paused])?;
    Ok(())
}

pub fn set_schedule_reminder(tx: &Transaction<'_>, task: &str, reminder: bool) -> PResult<()> {
    tx.execute("INSERT INTO board_schedule_options(task_id,reminder) VALUES(?,?) ON CONFLICT(task_id) DO UPDATE SET reminder=excluded.reminder", params![task, reminder])?;
    Ok(())
}

pub fn schedule_due(tx: &Transaction<'_>, task: &str) -> PResult<i64> {
    Ok(tx.query_row(
        "SELECT due_at FROM board_schedules WHERE task_id=?",
        [task],
        |row| row.get(0),
    )?)
}

pub fn set_schedule_due(tx: &Transaction<'_>, task: &str, due: i64) -> PResult<()> {
    tx.execute(
        "UPDATE board_schedules SET due_at=? WHERE task_id=?",
        params![due, task],
    )?;
    Ok(())
}

pub fn set_task_publication_fields(
    tx: &Transaction<'_>,
    task: &str,
    title: &str,
    instructions: &str,
    acceptance: &str,
) -> PResult<()> {
    tx.execute(
        "UPDATE board_tasks SET title=?,instructions=?,acceptance=? WHERE id=?",
        params![title, instructions, acceptance, task],
    )?;
    Ok(())
}

pub fn clear_conversation_context(tx: &Transaction<'_>, task: &str) -> PResult<()> {
    tx.execute(
        "DELETE FROM board_conversation_context WHERE task_id=?",
        [task],
    )?;
    Ok(())
}

pub fn set_reminder_result(tx: &Transaction<'_>, task: &str, at: i64) -> PResult<()> {
    tx.execute(
        "UPDATE board_tasks SET result=json_set(result,'$.reminder_completed_at',?) WHERE id=?",
        params![at, task],
    )?;
    Ok(())
}

pub type ScheduleRecord = (
    i64,
    Option<i64>,
    Option<String>,
    bool,
    Option<String>,
    String,
    Option<String>,
    bool,
);

pub fn schedule_record(tx: &Transaction<'_>, task: &str) -> PResult<Option<ScheduleRecord>> {
    Ok(tx.query_row(
        "SELECT s.due_at,s.interval_ms,o.calendar,coalesce(o.paused,0),w.path,t.title,s.last_task_id,coalesce(o.reminder,0)
         FROM board_schedules s JOIN board_tasks t ON t.id=s.task_id
         LEFT JOIN board_schedule_options o ON o.task_id=s.task_id
         LEFT JOIN board_file_watches w ON w.task_id=s.task_id WHERE s.task_id=?",
        [task], |row| Ok((row.get(0)?,row.get(1)?,row.get(2)?,row.get(3)?,row.get(4)?,row.get(5)?,row.get(6)?,row.get(7)?)),
    ).optional()?)
}

impl crate::Database {
    pub fn active_root_count(&self) -> PResult<usize> {
        let connection = self.lock()?;
        Ok(connection.query_row(
            "SELECT count(*) FROM board_tasks t WHERE parent_id IS NULL AND
             (state IN ('pending','running','waiting') OR (state='completed'
              AND coalesce(json_extract(t.result,'$.completion_kind'),'review')='review' AND NOT EXISTS(
                SELECT 1 FROM runs v WHERE v.review_task_id=t.id AND v.id=t.run_id AND v.review_decision='accepted')))",
            [],
            |row| row.get(0),
        )?)
    }

    pub fn due_schedule_rows(&self, at: i64, limit: usize) -> PResult<Vec<DueSchedule>> {
        self.transaction(|tx| due_schedules(tx, at, limit))
    }

    pub fn release_due_schedules(
        &self,
        checks: Vec<(String, Option<String>)>,
        actions: Vec<DueScheduleAction>,
        at: i64,
    ) -> PResult<usize> {
        self.immediate_transaction(|tx| {
            crate::repositories::plugin_state::require_enabled(tx)?;
            for (id, stamp) in &checks {
                update_watch_check(tx, id, at, stamp.as_deref())?;
            }
            for action in &actions {
                if let Some(next_due) = action.next_due {
                    crate::repositories::board_transitions::insert_task(
                        tx,
                        crate::repositories::board_transitions::TaskInsert {
                            id: &action.task_id,
                            root: &action.task_id,
                            parent: None,
                            title: &action.title,
                            instructions: &action.instructions,
                            acceptance: &action.acceptance,
                            depth: 0,
                            source: None,
                            state: "pending",
                            created_at: at,
                        },
                    )?;
                    crate::repositories::board_transitions::set_root_policy(
                        tx,
                        &action.task_id,
                        action.collaboration,
                        &action.review_level,
                        action.verification.as_deref(),
                    )?;
                    crate::repositories::energy::init(tx, &action.task_id, action.energy_budget)?;
                    crate::repositories::events::append_tx(
                        tx,
                        "board.task_published",
                        &action.task_id,
                        &json!({"root_id":action.task_id,"parent_id":null,"source_run_id":null,"state":"pending"}),
                        at,
                    )?;
                    if let Some(snapshot) = crate::repositories::conversation::schedule_context(
                        tx,
                        &action.task_id,
                        action.reference_task.as_deref(),
                        action.recent_turns,
                        action.older_turns,
                    )? {
                        crate::repositories::conversation::save_context(
                            tx,
                            &action.task_id,
                            &snapshot,
                        )?;
                    }
                    promote_watch(tx, &action.schedule_id)?;
                    update_schedule_next(tx, &action.schedule_id, next_due, &action.task_id)?;
                } else {
                    mark_task_pending_if_scheduled(tx, &action.schedule_id)?;
                    delete_schedule(tx, &action.schedule_id)?;
                }
                insert_fire(
                    tx,
                    &action.task_id,
                    &action.schedule_id,
                    action.due_at,
                    at,
                    action.reminder,
                )?;
                if action.reminder {
                    complete_reminder_result(tx, &action.task_id)?;
                    crate::repositories::board_transitions::settle(
                        tx,
                        &action.task_id,
                        "completed",
                        None,
                        at,
                    )?;
                    crate::repositories::events::append_tx(
                        tx,
                        "board.task_settled",
                        &action.task_id,
                        &json!({"state":"completed","error":null}),
                        at,
                    )?;
                }
                crate::repositories::events::append_tx(
                    tx,
                    "board.schedule_fired",
                    &action.task_id,
                    &json!({"schedule_id":action.schedule_id,"due_at":action.due_at}),
                    at,
                )?;
            }
            Ok(actions.len())
        })
    }

    pub fn schedule_folder_for_path(&self, path: &str) -> PResult<Option<String>> {
        self.transaction(|tx| folder_for_path(tx, path))
    }

    pub fn create_board_schedule(&self, command: CreateBoardSchedule<'_>) -> PResult<String> {
        self.immediate_transaction(|tx| {
            if let Some(value) = crate::repositories::board_transitions::replay(
                tx,
                "schedule",
                command.command_key,
                command.fingerprint,
            )? {
                return value["id"]
                    .as_str()
                    .map(str::to_owned)
                    .ok_or_else(|| crate::fault(500, "invalid_schedule_receipt"));
            }
            crate::repositories::plugin_state::require_enabled(tx)?;
            if schedule_count(tx)? >= command.max_schedules {
                return Err(crate::fault(409, "board_schedule_limit"));
            }
            if command.file_folder.is_some()
                != (command.file_path.is_some() && command.file_version.is_some())
            {
                return Err(crate::fault(400, "watch_registered_file_required"));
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
                    source: command.source_run_id,
                    state: "pending",
                    created_at: command.at,
                },
            )?;
            crate::repositories::board_transitions::set_root_policy(
                tx,
                command.id,
                command.collaboration,
                command.review_level,
                command.verification,
            )?;
            crate::repositories::energy::init(tx, command.id, command.energy_budget)?;
            mark_scheduled(tx, command.id)?;
            upsert_schedule(
                tx,
                command.id,
                command.due,
                command.interval,
                command.publication,
                command.calendar,
            )?;
            if command.reminder {
                set_schedule_reminder(tx, command.id, true)?;
            }
            clear_file_watch(tx, command.id)?;
            if let (Some(folder), Some(path), Some(version)) =
                (command.file_folder, command.file_path, command.file_version)
            {
                insert_file_watch(tx, command.id, folder, path, version)?;
            }
            if let Some(snapshot) = crate::repositories::conversation::schedule_context(
                tx,
                command.id,
                command.reference_task,
                command.recent_turns,
                command.older_turns,
            )? {
                crate::repositories::conversation::save_context(tx, command.id, &snapshot)?;
            }
            crate::repositories::events::append_tx(
                tx,
                "board.task_published",
                command.id,
                &json!({
                    "root_id": command.id,
                    "parent_id": null,
                    "source_run_id": command.source_run_id,
                    "state": "pending"
                }),
                command.at,
            )?;
            crate::repositories::events::append_tx(
                tx,
                "board.task_scheduled",
                command.id,
                &json!({"due_at": command.due, "interval_ms": command.interval}),
                command.at,
            )?;
            let response = json!({"id": command.id});
            crate::repositories::board_transitions::receipt(
                tx,
                "schedule",
                command.command_key,
                command.fingerprint,
                response,
            )?;
            Ok(command.id.to_owned())
        })
    }

    pub fn schedule_records(&self) -> PResult<Vec<(String, ScheduleRecord)>> {
        self.transaction(|tx| {
            scheduled_ids(tx)?
                .into_iter()
                .map(|id| {
                    let record = schedule_record(tx, &id)?
                        .ok_or_else(|| crate::fault(404, "schedule_not_found"))?;
                    Ok((id, record))
                })
                .collect()
        })
    }

    pub fn schedule_record_with_task(
        &self,
        task: &str,
    ) -> PResult<(ScheduleRecord, String, String)> {
        self.transaction(|tx| {
            let record = schedule_record(tx, task)?
                .ok_or_else(|| crate::fault(404, "schedule_not_found"))?;
            let task = crate::repositories::board::task_base(tx, task)?
                .ok_or_else(|| crate::fault(404, "board_task_not_found"))?;
            Ok((
                record,
                task["instructions"].as_str().unwrap_or_default().to_owned(),
                task["acceptance"].as_str().unwrap_or_default().to_owned(),
            ))
        })
    }

    pub fn schedule_publication(&self, task: &str) -> PResult<String> {
        self.transaction(|tx| schedule_publication(tx, task))
    }

    pub fn pause_schedule_command(
        &self,
        scope: &str,
        key: &str,
        fingerprint: &str,
        task: &str,
        at: i64,
    ) -> PResult<serde_json::Value> {
        self.immediate_transaction(|tx| {
            if let Some(value) =
                crate::repositories::board_transitions::replay(tx, scope, key, fingerprint)?
            {
                return Ok(value);
            }
            schedule_record(tx, task)?.ok_or_else(|| crate::fault(404, "schedule_not_found"))?;
            set_schedule_paused(tx, task, true)?;
            let response = serde_json::json!({"id":task,"paused":true});
            crate::repositories::events::append_tx(
                tx,
                "board.schedule_changed",
                task,
                &serde_json::json!({"action":"pause","schedule":response}),
                at,
            )?;
            crate::repositories::board_transitions::receipt(tx, scope, key, fingerprint, response)
        })
    }

    pub fn resume_schedule_command(
        &self,
        scope: &str,
        key: &str,
        fingerprint: &str,
        task: &str,
        due: Option<i64>,
        at: i64,
    ) -> PResult<serde_json::Value> {
        self.immediate_transaction(|tx| {
            if let Some(value) =
                crate::repositories::board_transitions::replay(tx, scope, key, fingerprint)?
            {
                return Ok(value);
            }
            schedule_record(tx, task)?.ok_or_else(|| crate::fault(404, "schedule_not_found"))?;
            if let Some(due) = due {
                set_schedule_due(tx, task, due)?;
            }
            set_schedule_paused(tx, task, false)?;
            let response = serde_json::json!({"id":task,"paused":false});
            crate::repositories::events::append_tx(
                tx,
                "board.schedule_changed",
                task,
                &serde_json::json!({"action":"resume","schedule":response}),
                at,
            )?;
            crate::repositories::board_transitions::receipt(tx, scope, key, fingerprint, response)
        })
    }

    pub fn update_schedule_reminder_command(
        &self,
        scope: &str,
        key: &str,
        fingerprint: &str,
        task: &str,
        reminder: bool,
        at: i64,
    ) -> PResult<serde_json::Value> {
        self.immediate_transaction(|tx| {
            if let Some(value) =
                crate::repositories::board_transitions::replay(tx, scope, key, fingerprint)?
            {
                return Ok(value);
            }
            schedule_record(tx, task)?.ok_or_else(|| crate::fault(404, "schedule_not_found"))?;
            set_schedule_reminder(tx, task, reminder)?;
            let response = serde_json::json!({"id":task,"reminder":reminder});
            crate::repositories::events::append_tx(
                tx,
                "board.schedule_changed",
                task,
                &serde_json::json!({"action":"update","schedule":response}),
                at,
            )?;
            crate::repositories::board_transitions::receipt(tx, scope, key, fingerprint, response)
        })
    }

    pub fn update_schedule_fields_command(
        &self,
        command: UpdateScheduleFieldsCommand<'_>,
    ) -> PResult<serde_json::Value> {
        self.immediate_transaction(|tx| {
            if let Some(value) = crate::repositories::board_transitions::replay(
                tx,
                command.scope,
                command.key,
                command.fingerprint,
            )? {
                return Ok(value);
            }
            schedule_record(tx, command.task)?
                .ok_or_else(|| crate::fault(404, "schedule_not_found"))?;
            set_task_publication_fields(
                tx,
                command.task,
                command.title,
                command.instructions,
                command.acceptance,
            )?;
            set_schedule_publication(tx, command.task, command.publication)?;
            if let Some(reminder) = command.reminder {
                set_schedule_reminder(tx, command.task, reminder)?;
            }
            let response = serde_json::json!({"id":command.task});
            crate::repositories::events::append_tx(
                tx,
                "board.schedule_changed",
                command.task,
                &serde_json::json!({"action":"update","schedule":response}),
                command.at,
            )?;
            crate::repositories::board_transitions::receipt(
                tx,
                command.scope,
                command.key,
                command.fingerprint,
                response,
            )
        })
    }

    pub fn update_schedule_rule_command(
        &self,
        command: UpdateScheduleRuleCommand<'_>,
    ) -> PResult<serde_json::Value> {
        self.immediate_transaction(|tx| {
            if let Some(value) = crate::repositories::board_transitions::replay(
                tx,
                command.scope,
                command.key,
                command.fingerprint,
            )? {
                return Ok(value);
            }
            schedule_record(tx, command.task)?
                .ok_or_else(|| crate::fault(404, "schedule_not_found"))?;
            if command.file_folder.is_some()
                != (command.file_path.is_some() && command.file_version.is_some())
            {
                return Err(crate::fault(400, "watch_registered_file_required"));
            }
            set_task_publication_fields(
                tx,
                command.task,
                command.title,
                command.instructions,
                command.acceptance,
            )?;
            upsert_schedule(
                tx,
                command.task,
                command.due,
                command.interval,
                command.publication,
                command.calendar,
            )?;
            clear_file_watch(tx, command.task)?;
            if let (Some(folder), Some(path), Some(version)) =
                (command.file_folder, command.file_path, command.file_version)
            {
                insert_file_watch(tx, command.task, folder, path, version)?;
            }
            if command.clear_context {
                clear_conversation_context(tx, command.task)?;
                if let Some(context) = command.context {
                    crate::repositories::conversation::save_context(tx, command.task, context)?;
                }
            }
            if let Some(reminder) = command.reminder {
                set_schedule_reminder(tx, command.task, reminder)?;
            }
            let response = serde_json::json!({"id":command.task});
            crate::repositories::events::append_tx(
                tx,
                "board.schedule_changed",
                command.task,
                &serde_json::json!({"action":"update","schedule":response}),
                command.at,
            )?;
            crate::repositories::board_transitions::receipt(
                tx,
                command.scope,
                command.key,
                command.fingerprint,
                response,
            )
        })
    }

    pub fn update_schedule_instructions_command(
        &self,
        command: UpdateScheduleInstructionsCommand<'_>,
    ) -> PResult<serde_json::Value> {
        self.immediate_transaction(|tx| {
            if let Some(value) = crate::repositories::board_transitions::replay(
                tx,
                command.scope,
                command.key,
                command.fingerprint,
            )? {
                return Ok(value);
            }
            schedule_record(tx, command.task)?
                .ok_or_else(|| crate::fault(404, "schedule_not_found"))?;
            set_task_publication_fields(
                tx,
                command.task,
                command.title,
                command.instructions,
                command.acceptance,
            )?;
            set_schedule_publication(tx, command.task, command.publication)?;
            clear_conversation_context(tx, command.task)?;
            if let Some(context) = command.context {
                crate::repositories::conversation::save_context(tx, command.task, context)?;
            }
            if let Some(reminder) = command.reminder {
                set_schedule_reminder(tx, command.task, reminder)?;
            }
            let response = serde_json::json!({"id":command.task});
            crate::repositories::events::append_tx(
                tx,
                "board.schedule_changed",
                command.task,
                &serde_json::json!({"action":"update","schedule":response}),
                command.at,
            )?;
            crate::repositories::board_transitions::receipt(
                tx,
                command.scope,
                command.key,
                command.fingerprint,
                response,
            )
        })
    }
}

pub type ScheduleProjection = (i64, Option<i64>, Option<String>, bool, bool, bool);

pub fn schedule_projection(tx: &Transaction<'_>, task: &str) -> PResult<ScheduleProjection> {
    Ok(tx.query_row(
        "SELECT s.due_at,s.interval_ms,o.calendar,coalesce(o.paused,0),w.task_id IS NOT NULL,coalesce(o.reminder,0)
         FROM board_schedules s LEFT JOIN board_schedule_options o ON o.task_id=s.task_id
         LEFT JOIN board_file_watches w ON w.task_id=s.task_id WHERE s.task_id=?",
        [task],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?, row.get(5)?)),
    )?)
}

pub type ScheduleFireRecord = (String, i64, i64, bool);

pub fn schedule_fire_record(
    tx: &Transaction<'_>,
    task: &str,
) -> PResult<Option<ScheduleFireRecord>> {
    Ok(tx
        .query_row(
            "SELECT schedule_id,due_at,fired_at,reminder FROM board_schedule_fires WHERE task_id=?",
            [task],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .optional()?)
}

pub fn scheduled_ids(tx: &Transaction<'_>) -> PResult<Vec<String>> {
    let mut statement =
        tx.prepare("SELECT task_id FROM board_schedules ORDER BY due_at,task_id")?;
    statement
        .query_map([], |row| row.get(0))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(Into::into)
}

pub fn watched_samples(tx: &Transaction<'_>, at: i64) -> PResult<Vec<(String, String)>> {
    let mut statement = tx.prepare(
        "SELECT w.task_id,w.path FROM board_file_watches w
         JOIN board_schedules s ON s.task_id=w.task_id
         JOIN colony_environment_folders f ON f.id=w.folder_id
         LEFT JOIN board_schedule_options o ON o.task_id=s.task_id
         WHERE coalesce(o.paused,0)=0 AND w.checked_at<=? AND s.due_at<=? ORDER BY w.checked_at LIMIT 16",
    )?;
    statement
        .query_map(params![at - 1000, at], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(Into::into)
}

impl crate::Database {
    pub fn watched_schedule_samples(&self, at: i64) -> PResult<Vec<(String, String)>> {
        let connection = self.lock()?;
        let mut statement = connection.prepare(
            "SELECT w.task_id,w.path FROM board_file_watches w
             JOIN board_schedules s ON s.task_id=w.task_id
             JOIN colony_environment_folders f ON f.id=w.folder_id
             LEFT JOIN board_schedule_options o ON o.task_id=s.task_id
             WHERE coalesce(o.paused,0)=0 AND w.checked_at<=? AND s.due_at<=? ORDER BY w.checked_at LIMIT 16",
        )?;
        statement
            .query_map(rusqlite::params![at - 1000, at], |row| {
                Ok((row.get(0)?, row.get(1)?))
            })?
            .collect::<Result<Vec<_>, _>>()
            .map_err(Into::into)
    }

    pub fn complete_reminder(&self, task: &str, at: i64) -> PResult<()> {
        self.immediate_transaction(|tx| {
            let base = crate::repositories::board::task_base(tx, task)?
                .ok_or_else(|| crate::fault(404, "board_task_not_found"))?;
            let fire = schedule_fire_record(tx, task)?
                .ok_or_else(|| crate::fault(409, "not_a_due_reminder"))?;
            if !fire.3 {
                return Err(crate::fault(409, "not_a_due_reminder"));
            }
            if base["result"]["reminder_completed_at"].is_null() {
                set_reminder_result(tx, task, at)?;
                crate::repositories::events::append_tx(
                    tx,
                    "board.reminder_completed",
                    task,
                    &serde_json::json!({}),
                    at,
                )?;
            }
            Ok(())
        })
    }
}

pub fn update_watch_check(
    tx: &Transaction<'_>,
    task: &str,
    at: i64,
    stamp: Option<&str>,
) -> PResult<()> {
    tx.execute(
        "UPDATE board_file_watches SET checked_at=?1,
         changed_at=CASE WHEN ?2 IS NULL OR version=?2 THEN NULL WHEN candidate IS ?2 THEN changed_at ELSE ?1 END,
         candidate=CASE WHEN version=?2 THEN NULL ELSE ?2 END WHERE task_id=?3 AND checked_at<?1",
        params![at, stamp, task],
    )?;
    Ok(())
}

pub type DueSchedule = (String, i64, Option<i64>, String, Option<String>, bool);

pub fn due_schedules(tx: &Transaction<'_>, at: i64, limit: usize) -> PResult<Vec<DueSchedule>> {
    let mut statement = tx.prepare(
        "SELECT s.task_id,s.due_at,s.interval_ms,s.publication,o.calendar,coalesce(o.reminder,0) FROM board_schedules s
         LEFT JOIN board_tasks last ON last.id=s.last_task_id LEFT JOIN board_file_watches w ON w.task_id=s.task_id
         LEFT JOIN colony_environment_folders f ON f.id=w.folder_id LEFT JOIN board_schedule_options o ON o.task_id=s.task_id
         WHERE coalesce(o.paused,0)=0 AND s.due_at<=? AND (w.task_id IS NULL OR (w.checked_at=?1 AND w.changed_at<=?1-1000 AND f.id IS NOT NULL))
           AND (last.id IS NULL OR last.state NOT IN ('pending','running','waiting')) ORDER BY s.due_at,s.task_id LIMIT ?",
    )?;
    statement
        .query_map(params![at, limit], |row| {
            Ok((
                row.get(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
                row.get(5)?,
            ))
        })?
        .collect::<Result<Vec<_>, _>>()
        .map_err(Into::into)
}

pub fn promote_watch(tx: &Transaction<'_>, schedule: &str) -> PResult<()> {
    tx.execute("UPDATE board_file_watches SET version=candidate,candidate=NULL,changed_at=NULL WHERE task_id=? AND candidate IS NOT NULL", [schedule])?;
    Ok(())
}

pub fn update_schedule_next(
    tx: &Transaction<'_>,
    schedule: &str,
    due: i64,
    task: &str,
) -> PResult<()> {
    tx.execute(
        "UPDATE board_schedules SET due_at=?,last_task_id=? WHERE task_id=?",
        params![due, task, schedule],
    )?;
    Ok(())
}

pub fn mark_task_pending_if_scheduled(tx: &Transaction<'_>, task: &str) -> PResult<()> {
    tx.execute(
        "UPDATE board_tasks SET state='pending' WHERE id=? AND state='scheduled'",
        [task],
    )?;
    Ok(())
}

pub fn delete_schedule(tx: &Transaction<'_>, task: &str) -> PResult<()> {
    tx.execute("DELETE FROM board_schedules WHERE task_id=?", [task])?;
    Ok(())
}

pub fn insert_fire(
    tx: &Transaction<'_>,
    task: &str,
    schedule: &str,
    due: i64,
    at: i64,
    reminder: bool,
) -> PResult<()> {
    tx.execute("INSERT INTO board_schedule_fires(task_id,schedule_id,due_at,fired_at,reminder) VALUES(?,?,?,?,?)", params![task, schedule, due, at, reminder])?;
    Ok(())
}

pub fn complete_reminder_result(tx: &Transaction<'_>, task: &str) -> PResult<()> {
    tx.execute("UPDATE board_tasks SET result=json_object('output',instructions,'completion_kind','reply') WHERE id=?", [task])?;
    Ok(())
}

pub fn set_reminder_completed(tx: &Transaction<'_>, task: &str, at: i64) -> PResult<()> {
    tx.execute(
        "UPDATE board_tasks SET result=json_set(result,'$.reminder_completed_at',?) WHERE id=?",
        params![at, task],
    )?;
    Ok(())
}
