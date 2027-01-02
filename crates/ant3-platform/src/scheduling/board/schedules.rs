use super::*;
pub use ant3_automation::schedule::Schedule;
pub(super) use ant3_automation::schedule::{Calendar, MAX_SCHEDULES, next_due, version};

pub(super) fn project_storage(task: &mut Value) -> PResult<()> {
    let schedule = task["_schedule"]["projection"].clone();
    if task["state"] == "scheduled" {
        let Some(values) = schedule.as_array() else {
            return Ok(());
        };
        if values.len() != 6 {
            return Ok(());
        }
        let due = values[0].as_i64().unwrap_or_default();
        let interval = values[1].as_i64();
        let calendar = values[2].clone();
        let paused = values[3].as_bool().unwrap_or(false);
        let watch = values[4].as_bool().unwrap_or(false);
        let reminder = values[5].as_bool().unwrap_or(false);
        let calendar: Option<Calendar> = calendar.as_str().map(serde_json::from_str).transpose()?;
        task["schedule_rule"] = if watch {
            json!({"file_watch":true})
        } else if let Some(rule) = &calendar {
            json!({"calendar":rule})
        } else if let Some(ms) = interval {
            json!({"every_ms":ms})
        } else {
            json!({"at":due})
        };
        task["schedule_paused"] = json!(paused);
        task["reminder"] = json!(reminder);
        if !paused {
            task["scheduled_at"] = json!(due);
            if !watch {
                let mut dates = vec![due];
                for _ in 1..8 {
                    let last = *dates.last().unwrap();
                    if let Some(rule) = &calendar {
                        dates.push(
                            rule.next(last)
                                .map_err(|_| fault(400, "invalid_task_calendar"))?,
                        );
                    } else if let Some(ms) = interval {
                        dates.push(last + ms);
                    } else {
                        break;
                    }
                }
                task["notification_dates"] = json!(dates);
            }
        }
    } else if task["parent_id"].is_null()
        && let Some(values) = schedule["fire"].as_array()
        && values.len() == 4
    {
        task["schedule_id"] = values[0].clone();
        task["schedule_due_at"] = values[1].clone();
        task["schedule_fired_at"] = values[2].clone();
        task["reminder_completed_at"] = task["result"]["reminder_completed_at"].clone();
        task["reminder"] = values[3].clone();
    }
    task.as_object_mut()
        .map(|object| object.remove("_schedule"));
    Ok(())
}

impl Store {
    pub fn schedule_board_task(
        &self,
        publication: &PublishInput,
        schedule: &Schedule,
        key: &str,
    ) -> PResult<Value> {
        self.schedule_board_task_with_reminder(publication, schedule, key, false)
    }

    pub fn schedule_board_task_with_reminder(
        &self,
        publication: &PublishInput,
        schedule: &Schedule,
        key: &str,
        reminder: bool,
    ) -> PResult<Value> {
        self.schedule_board_task_with_source(publication, schedule, key, reminder, None)
    }

    pub fn schedule_board_task_with_source(
        &self,
        publication: &PublishInput,
        schedule: &Schedule,
        key: &str,
        reminder: bool,
        source_run_id: Option<&str>,
    ) -> PResult<Value> {
        key_valid(key)?;
        let fingerprint = serde_json::to_string(&(publication, schedule))?;
        publication.validate()?;
        let at = now();
        let (due, interval, calendar) = schedule.timing(at).map_err(|code| fault(400, &code))?;
        let settings = self.settings_config()?;
        let plugin_id = crate::builtin_manifests::builtin_registry()?
            .tool_owner("schedule.change")
            .ok_or_else(|| fault(500, "plugin_manifest_missing"))?;
        let max_schedules = self
            .plugin_setting_i64(plugin_id, "automation.schedule", "max_schedules")?
            .unwrap_or(MAX_SCHEDULES as i64)
            .clamp(1, 1000) as usize;
        let review_level = crate::core_host::scheduling::board::root_review_level(
            settings.collaboration,
            settings.review_level,
            publication,
        )?;
        let review_level = json!(review_level)
            .as_str()
            .ok_or_else(|| fault(500, "invalid_review_level"))?
            .to_owned();
        let verification = publication
            .verification
            .as_ref()
            .map(serde_json::to_string)
            .transpose()?;
        let publication_body = serde_json::to_string(publication)?;
        let (file_folder, file_path, file_version) = match schedule {
            Schedule::File(path) => {
                let folder = self
                    .database()
                    .schedule_folder_for_path(path)?
                    .ok_or_else(|| fault(400, "watch_registered_file_required"))?;
                let version =
                    version(path).ok_or_else(|| fault(400, "watch_registered_file_required"))?;
                (Some(folder), Some(path.clone()), Some(version))
            }
            _ => (None, None, None),
        };
        let id = crate::identity::new_id();
        let id = self.database().create_board_schedule(
            ant3_storage::repositories::schedules::CreateBoardSchedule {
                id: &id,
                title: &publication.title,
                instructions: &publication.instructions,
                acceptance: &publication.acceptance,
                collaboration: settings.collaboration,
                review_level: &review_level,
                verification: verification.as_deref(),
                energy_budget: publication
                    .energy_budget
                    .unwrap_or(settings.energy.default_budget),
                due,
                interval,
                publication: &publication_body,
                calendar: calendar.as_deref(),
                file_folder: file_folder.as_deref(),
                file_path: file_path.as_deref(),
                file_version: file_version.as_deref(),
                reference_task: crate::core_host::board::task_reference(&publication.instructions)
                    .map(|(id, _)| id),
                recent_turns: crate::core_host::limits::CONVERSATION_RECENT_TURNS,
                older_turns: crate::core_host::limits::CONVERSATION_OLDER_EXCERPTS,
                command_key: key,
                fingerprint: &fingerprint,
                at,
                max_schedules,
                reminder,
                source_run_id,
            },
        )?;
        self.board_task(&id)
    }

    pub fn set_schedule_paused(&self, id: &str, paused: bool, key: &str) -> PResult<Value> {
        self.require_plugin_enabled("ant3-automation")?;
        key_valid(key)?;
        let fingerprint = json!({"id": id, "paused": paused}).to_string();
        let at = now();
        if paused {
            self.database()
                .pause_schedule_command("schedule.http", key, &fingerprint, id, at)?;
        } else {
            let (record, _, _) = self.database().schedule_record_with_task(id)?;
            let (due, interval, calendar, is_paused, file, _, _, _) = record;
            let next_due = if is_paused && due <= at {
                Some(match (calendar, interval, file) {
                    (Some(rule), _, _) => serde_json::from_str::<Calendar>(&rule)?
                        .next(at)
                        .map_err(|_| fault(400, "invalid_task_calendar"))?,
                    (_, Some(interval), _) => at - (at - due) % interval + interval,
                    (_, _, Some(_)) => at,
                    _ => return Err(fault(409, "expired_schedule_update_time_first")),
                })
            } else {
                None
            };
            self.database().resume_schedule_command(
                "schedule.http",
                key,
                &fingerprint,
                id,
                next_due,
                at,
            )?;
        }
        self.board_task(id)
    }

    pub fn release_due_board_tasks(&self, at: i64) -> PResult<usize> {
        if !self.core_enabled()? {
            return Ok(0);
        }
        let samples = self.database().watched_schedule_samples(at)?;
        let checks: Vec<_> = samples
            .into_iter()
            .map(|(id, path)| (id, version(&path)))
            .collect();
        let room = crate::core_host::limits::BOARD_ACTIVE_ROOTS
            .saturating_sub(self.database().active_root_count()?);
        if room == 0 {
            return Ok(0);
        }
        let rows = self.database().due_schedule_rows(at, room.min(8))?;
        let settings = self.settings_config()?;
        let actions = rows
            .into_iter()
            .map(
                |(schedule_id, due_at, interval, publication, calendar, reminder)| {
                    let next_due = next_due(calendar.as_deref(), interval, due_at, at)
                        .map_err(|code| fault(400, &code))?;
                    let (task_id, fields) = if next_due.is_some() {
                        let publication: PublishInput = serde_json::from_str(&publication)?;
                        let review_level = crate::core_host::scheduling::board::root_review_level(
                            settings.collaboration,
                            settings.review_level,
                            &publication,
                        )?;
                        let verification = publication
                            .verification
                            .as_ref()
                            .map(serde_json::to_string)
                            .transpose()?;
                        let reference_task =
                            crate::core_host::board::task_reference(&publication.instructions)
                                .map(|(id, _)| id.to_owned());
                        let publication_body = serde_json::to_string(&publication)?;
                        let title = publication.title;
                        let instructions = publication.instructions;
                        let acceptance = publication.acceptance;
                        (
                            new_id(),
                            (
                                title,
                                instructions,
                                acceptance,
                                settings.collaboration,
                                json!(review_level).as_str().unwrap_or_default().to_owned(),
                                verification,
                                publication
                                    .energy_budget
                                    .unwrap_or(settings.energy.default_budget),
                                reference_task,
                                publication_body,
                            ),
                        )
                    } else {
                        (
                            schedule_id.clone(),
                            (
                                String::new(),
                                String::new(),
                                String::new(),
                                false,
                                String::new(),
                                None,
                                0,
                                None,
                                String::new(),
                            ),
                        )
                    };
                    Ok(ant3_storage::repositories::schedules::DueScheduleAction {
                        schedule_id,
                        due_at,
                        next_due,
                        task_id,
                        reminder,
                        publication: fields.8,
                        title: fields.0,
                        instructions: fields.1,
                        acceptance: fields.2,
                        collaboration: fields.3,
                        review_level: fields.4,
                        verification: fields.5,
                        energy_budget: fields.6,
                        reference_task: fields.7,
                        recent_turns: crate::core_host::limits::CONVERSATION_RECENT_TURNS,
                        older_turns: crate::core_host::limits::CONVERSATION_OLDER_EXCERPTS,
                    })
                },
            )
            .collect::<PResult<Vec<_>>>()?;
        self.database().release_due_schedules(checks, actions, at)
    }
}

fn describe_storage_record(
    id: &str,
    record: ant3_storage::repositories::schedules::ScheduleRecord,
    details: Option<(String, String)>,
) -> Value {
    let (due, interval, calendar, paused, file, title, last_task_id, reminder) = record;
    ant3_automation::schedule::describe(&ant3_automation::schedule::ScheduleSummary {
        id,
        due_at: due,
        interval_ms: interval,
        calendar: calendar.as_deref(),
        paused,
        file: file.as_deref(),
        title: &title,
        last_task_id: last_task_id.as_deref(),
        reminder,
        instructions: details
            .as_ref()
            .map(|(instructions, acceptance)| (instructions.as_str(), acceptance.as_str())),
    })
}

pub(super) fn list_storage(store: &Store, id: Option<&str>) -> PResult<Value> {
    if let Some(id) = id {
        let (record, instructions, acceptance) = store.database().schedule_record_with_task(id)?;
        return Ok(describe_storage_record(
            id,
            record,
            Some((instructions, acceptance)),
        ));
    }
    let items = store
        .database()
        .schedule_records()?
        .into_iter()
        .map(|(id, record)| describe_storage_record(&id, record, None))
        .collect::<Vec<_>>();
    Ok(ant3_automation::schedule::list_response(
        items,
        now(),
        ant3_automation::schedule::local_timezone().as_deref(),
    ))
}

impl Store {
    pub fn complete_reminder(&self, id: &str) -> PResult<Value> {
        self.database().complete_reminder(id, now())?;
        self.board_task(id)
    }
}
