//! Persistent actions available to the owner of a user-initiated root task.
use super::*;
use ant3::{
    CancellationToken, Error,
    skills::{LoadedSkill, Skill, SkillInfo},
};
use ant3_plugin_api::execution::Configuration;
use ant3_storage::repositories::user_skills as persistence;
use std::sync::Arc;

const MAX_SKILLS: usize = 32;
const BUILTINS: Option<AntKind> = Some(AntKind::Soldier);

struct UserSkill {
    info: SkillInfo,
    revision: String,
    instructions: String,
}

#[async_trait::async_trait]
impl Skill for UserSkill {
    fn info(&self) -> SkillInfo {
        self.info.clone()
    }
    fn cache_revision(&self) -> Option<&str> {
        Some(&self.revision)
    }
    async fn load(&self, cancel: CancellationToken) -> ant3::Result<LoadedSkill> {
        if cancel.is_cancelled() {
            return Err(Error::new("cancelled"));
        }
        Ok(LoadedSkill {
            info: self.info(),
            revision: self.revision.clone(),
            instructions: self.instructions.clone(),
        })
    }
}

fn reserved(name: &str) -> bool {
    ant3_core::roles::skill_options(BUILTINS).contains(&name)
        || matches!(name, "skill_load" | "tool_load")
}

impl Store {
    pub fn user_skill_names(&self) -> PResult<Vec<String>> {
        Ok(persistence::names(self.database())?
            .into_iter()
            .filter(|name| !reserved(name))
            .collect())
    }
    pub fn user_skills(&self, config: &Configuration) -> PResult<Vec<Arc<dyn Skill>>> {
        let records = self.database().user_skill_records()?;
        let skills = records
            .into_iter()
            .filter(|row| {
                !reserved(&row.name)
                    && config
                        .skills
                        .as_ref()
                        .is_none_or(|enabled| enabled.contains(&row.name))
            })
            .map(|row| {
                Arc::new(UserSkill {
                    info: SkillInfo {
                        name: row.name,
                        description: format!("用户技能 · {}", row.description),
                    },
                    instructions: row.instructions,
                    revision: row.revision.to_string(),
                }) as Arc<dyn Skill>
            })
            .collect();
        Ok(skills)
    }
}

fn skill_list_storage(store: &Store, name: Option<&str>) -> PResult<Value> {
    if let Some(name) = name {
        return store.database().user_skill_detail(name);
    }
    Ok(json!({
        "items":store.database().user_skill_summaries()?,
        "reserved":ant3_core::roles::skill_options(BUILTINS)
    }))
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Save {
    name: String,
    description: String,
    instructions: String,
    expected_revision: i64,
}
fn save_direct(store: &Store, args: Value, scope_root: &str, turn: i64) -> PResult<Value> {
    let invalid = || fault(400, "invalid_user_skill");
    let mut fields = args.as_object().cloned().ok_or_else(invalid)?;
    let key = fields
        .remove("command_key")
        .and_then(|value| value.as_str().map(str::to_owned))
        .ok_or_else(|| fault(400, "invalid_command_key"))?;
    key_valid(&key)?;
    let fingerprint = Value::Object(fields.clone()).to_string();
    let Save {
        name,
        description,
        instructions,
        expected_revision,
    } = serde_json::from_value(Value::Object(fields)).map_err(|_| invalid())?;
    if name.len() > 64
        || !name.starts_with(|c: char| c.is_ascii_lowercase())
        || !name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"_-".contains(&b))
        || reserved(&name)
        || description.trim().is_empty()
        || description.chars().count() > 160
        || description.chars().any(char::is_control)
        || instructions.trim().is_empty()
        || instructions.len() > 16384
        || expected_revision < 0
    {
        return Err(invalid());
    }
    let scope = format!("platform.skill.save:{scope_root}:{turn}");
    store.database().save_user_skill_command(
        ant3_storage::repositories::user_skills::UserSkillCommand {
            scope: &scope,
            key: &key,
            fingerprint: &fingerprint,
            name: &name,
            description: description.trim(),
            instructions: instructions.trim(),
            expected_revision,
            max_skills: MAX_SKILLS,
            at: now(),
        },
    )
}

fn pause_schedule_storage(
    store: &Store,
    args: Value,
    scope_root: &str,
    turn: i64,
) -> PResult<Value> {
    let mut fields = args.as_object().cloned().ok_or_else(|| fault(400, "invalid_schedule_change"))?;
    if fields.get("action").and_then(Value::as_str) != Some("pause")
        || fields.keys().any(|key| !matches!(key.as_str(), "action" | "id" | "command_key"))
    {
        return Err(fault(400, "invalid_schedule_change"));
    }
    let id = fields
        .get("id")
        .and_then(Value::as_str)
        .ok_or_else(|| fault(400, "invalid_schedule_change"))?
        .to_owned();
    let key = fields
        .remove("command_key")
        .and_then(|value| value.as_str().map(str::to_owned))
        .ok_or_else(|| fault(400, "invalid_command_key"))?;
    key_valid(&key)?;
    let fingerprint = Value::Object(fields).to_string();
    let scope = format!("platform.schedule.change:{scope_root}:{turn}");
    store.database().pause_schedule_command(&scope, &key, &fingerprint, &id, now())?;
    schedules::list_storage(store, Some(&id))
}

fn resume_schedule_storage(
    store: &Store,
    args: Value,
    scope_root: &str,
    turn: i64,
) -> PResult<Value> {
    let mut fields = args.as_object().cloned().ok_or_else(|| fault(400, "invalid_schedule_change"))?;
    if fields.get("action").and_then(Value::as_str) != Some("resume")
        || fields.keys().any(|key| !matches!(key.as_str(), "action" | "id" | "command_key"))
    {
        return Err(fault(400, "invalid_schedule_change"));
    }
    let id = fields
        .get("id")
        .and_then(Value::as_str)
        .ok_or_else(|| fault(400, "invalid_schedule_change"))?
        .to_owned();
    let key = fields
        .remove("command_key")
        .and_then(|value| value.as_str().map(str::to_owned))
        .ok_or_else(|| fault(400, "invalid_command_key"))?;
    key_valid(&key)?;
    let fingerprint = Value::Object(fields).to_string();
    let (record, _, _) = store.database().schedule_record_with_task(&id)?;
    let (due, interval, calendar, paused, file, _, _, _) = record;
    let at = now();
    let next_due = if paused && due <= at {
        Some(match (calendar, interval, file) {
            (Some(rule), _, _) => serde_json::from_str::<schedules::Calendar>(&rule)?.next(at)?,
            (_, Some(interval), _) => at - (at - due) % interval + interval,
            (_, _, Some(_)) => at,
            _ => return Err(fault(409, "expired_schedule_update_time_first")),
        })
    } else {
        None
    };
    let scope = format!("platform.schedule.change:{scope_root}:{turn}");
    store.database().resume_schedule_command(
        &scope,
        &key,
        &fingerprint,
        &id,
        next_due,
        at,
    )?;
    schedules::list_storage(store, Some(&id))
}

fn update_schedule_reminder_storage(
    store: &Store,
    args: Value,
    scope_root: &str,
    turn: i64,
) -> PResult<Value> {
    let mut fields = args.as_object().cloned().ok_or_else(|| fault(400, "invalid_schedule_change"))?;
    if fields.get("action").and_then(Value::as_str) != Some("update")
        || fields.get("reminder").and_then(Value::as_bool).is_none()
        || fields.keys().any(|key| !matches!(key.as_str(), "action" | "id" | "reminder" | "command_key"))
    {
        return Err(fault(400, "invalid_schedule_change"));
    }
    let id = fields
        .get("id")
        .and_then(Value::as_str)
        .ok_or_else(|| fault(400, "invalid_schedule_change"))?
        .to_owned();
    let reminder = fields["reminder"].as_bool().unwrap();
    let key = fields
        .remove("command_key")
        .and_then(|value| value.as_str().map(str::to_owned))
        .ok_or_else(|| fault(400, "invalid_command_key"))?;
    key_valid(&key)?;
    let fingerprint = Value::Object(fields).to_string();
    let scope = format!("platform.schedule.change:{scope_root}:{turn}");
    store.database().update_schedule_reminder_command(
        &scope,
        &key,
        &fingerprint,
        &id,
        reminder,
        now(),
    )?;
    schedules::list_storage(store, Some(&id))
}

fn update_schedule_fields_storage(
    store: &Store,
    args: Value,
    scope_root: &str,
    turn: i64,
) -> PResult<Value> {
    let original = args.clone();
    let mut fields = args
        .as_object()
        .cloned()
        .ok_or_else(|| fault(400, "invalid_schedule_change"))?;
    if fields.get("action").and_then(Value::as_str) != Some("update")
        || fields
            .keys()
            .any(|key| !matches!(
                key.as_str(),
                "action" | "id" | "title" | "acceptance" | "reminder" | "command_key"
            ))
    {
        return Err(fault(400, "invalid_schedule_change"));
    }
    let id = fields
        .get("id")
        .and_then(Value::as_str)
        .ok_or_else(|| fault(400, "invalid_schedule_change"))?
        .to_owned();
    let title = fields
        .remove("title")
        .map(serde_json::from_value::<String>)
        .transpose()?;
    let acceptance = fields
        .remove("acceptance")
        .map(serde_json::from_value::<String>)
        .transpose()?;
    let reminder = fields
        .remove("reminder")
        .map(serde_json::from_value::<bool>)
        .transpose()?;
    if title.is_none() && acceptance.is_none() && reminder.is_none() {
        return Err(fault(400, "invalid_schedule_change"));
    }
    let key = fields
        .remove("command_key")
        .and_then(|value| value.as_str().map(str::to_owned))
        .ok_or_else(|| fault(400, "invalid_command_key"))?;
    key_valid(&key)?;
    let mut fingerprint_fields = original
        .as_object()
        .cloned()
        .ok_or_else(|| fault(400, "invalid_schedule_change"))?;
    fingerprint_fields.remove("command_key");
    let fingerprint = Value::Object(fingerprint_fields).to_string();
    let current = store.database().schedule_publication(&id)?;
    let mut input: PublishInput = serde_json::from_str(&current)?;
    if let Some(title) = title {
        input.title = title;
    }
    if let Some(acceptance) = acceptance {
        input.acceptance = acceptance;
    }
    input.validate()?;
    let publication = serde_json::to_string(&input)?;
    let scope = format!("platform.schedule.change:{scope_root}:{turn}");
    store.database().update_schedule_fields_command(
        ant3_storage::repositories::schedules::UpdateScheduleFieldsCommand {
            scope: &scope,
            key: &key,
            fingerprint: &fingerprint,
            task: &id,
            title: &input.title,
            instructions: &input.instructions,
            acceptance: &input.acceptance,
            publication: &publication,
            reminder,
            at: now(),
        },
    )?;
    schedules::list_storage(store, Some(&id))
}

fn update_schedule_rule_storage(
    store: &Store,
    args: Value,
    scope_root: &str,
    turn: i64,
) -> PResult<Value> {
    let original = args.clone();
    let mut fields = args
        .as_object()
        .cloned()
        .ok_or_else(|| fault(400, "invalid_schedule_change"))?;
    if fields.get("action").and_then(Value::as_str) != Some("update")
        || fields
            .keys()
            .any(|key| !matches!(
                key.as_str(),
                "action" | "id" | "title" | "instructions" | "acceptance" | "rule" | "reminder" | "command_key"
            ))
    {
        return Err(fault(400, "invalid_schedule_change"));
    }
    let id = fields
        .get("id")
        .and_then(Value::as_str)
        .ok_or_else(|| fault(400, "invalid_schedule_change"))?
        .to_owned();
    let rule = fields
        .remove("rule")
        .map(serde_json::from_value::<schedules::Schedule>)
        .transpose()?
        .ok_or_else(|| fault(400, "invalid_schedule_change"))?;
    let title = fields
        .remove("title")
        .map(serde_json::from_value::<String>)
        .transpose()?;
    let acceptance = fields
        .remove("acceptance")
        .map(serde_json::from_value::<String>)
        .transpose()?;
    let instructions = fields
        .remove("instructions")
        .map(serde_json::from_value::<String>)
        .transpose()?;
    let reminder = fields
        .remove("reminder")
        .map(serde_json::from_value::<bool>)
        .transpose()?;
    let key = fields
        .remove("command_key")
        .and_then(|value| value.as_str().map(str::to_owned))
        .ok_or_else(|| fault(400, "invalid_command_key"))?;
    key_valid(&key)?;
    let current = store.database().schedule_publication(&id)?;
    let mut input: PublishInput = serde_json::from_str(&current)?;
    if let Some(title) = title {
        input.title = title;
    }
    if let Some(acceptance) = acceptance {
        input.acceptance = acceptance;
    }
    let mut clear_context = false;
    let context = if let Some(instructions) = instructions {
        clear_context = true;
        input.instructions = instructions;
        let reference = ant3_core::board::task_reference(&input.instructions).map(|(id, _)| id);
        store.database().schedule_context(
            &id,
            reference,
            ant3_core::limits::CONVERSATION_RECENT_TURNS,
            ant3_core::limits::CONVERSATION_OLDER_EXCERPTS,
        )?
    } else {
        None
    };
    input.validate()?;
    let at = now();
    let (due, interval, calendar) = rule.timing(at)?;
    let (file_folder, file_path, file_version) = match &rule {
        schedules::Schedule::File(path) => {
            let folder = store
                .database()
                .schedule_folder_for_path(path)?
                .ok_or_else(|| fault(400, "watch_registered_file_required"))?;
            let version = schedules::version(path)
                .ok_or_else(|| fault(400, "watch_registered_file_required"))?;
            (Some(folder), Some(path.clone()), Some(version))
        }
        _ => (None, None, None),
    };
    let publication = serde_json::to_string(&input)?;
    let scope = format!("platform.schedule.change:{scope_root}:{turn}");
    let mut fingerprint_fields = original
        .as_object()
        .cloned()
        .ok_or_else(|| fault(400, "invalid_schedule_change"))?;
    fingerprint_fields.remove("command_key");
    let fingerprint = Value::Object(fingerprint_fields).to_string();
    store.database().update_schedule_rule_command(
        ant3_storage::repositories::schedules::UpdateScheduleRuleCommand {
            scope: &scope,
            key: &key,
            fingerprint: &fingerprint,
            task: &id,
            title: &input.title,
            instructions: &input.instructions,
            acceptance: &input.acceptance,
            publication: &publication,
            due,
            interval,
            calendar: calendar.as_deref(),
            file_folder: file_folder.as_deref(),
            file_path: file_path.as_deref(),
            file_version: file_version.as_deref(),
            context: context.as_deref(),
            clear_context,
            reminder,
            at,
        },
    )?;
    schedules::list_storage(store, Some(&id))
}

fn update_schedule_instructions_storage(
    store: &Store,
    args: Value,
    scope_root: &str,
    turn: i64,
) -> PResult<Value> {
    let original = args.clone();
    let mut fields = args
        .as_object()
        .cloned()
        .ok_or_else(|| fault(400, "invalid_schedule_change"))?;
    if fields.get("action").and_then(Value::as_str) != Some("update")
        || fields
            .keys()
            .any(|key| !matches!(
                key.as_str(),
                "action" | "id" | "title" | "instructions" | "acceptance" | "reminder" | "command_key"
            ))
    {
        return Err(fault(400, "invalid_schedule_change"));
    }
    let id = fields
        .get("id")
        .and_then(Value::as_str)
        .ok_or_else(|| fault(400, "invalid_schedule_change"))?
        .to_owned();
    let instructions = fields
        .remove("instructions")
        .map(serde_json::from_value::<String>)
        .transpose()?
        .ok_or_else(|| fault(400, "invalid_schedule_change"))?;
    let title = fields
        .remove("title")
        .map(serde_json::from_value::<String>)
        .transpose()?;
    let acceptance = fields
        .remove("acceptance")
        .map(serde_json::from_value::<String>)
        .transpose()?;
    let reminder = fields
        .remove("reminder")
        .map(serde_json::from_value::<bool>)
        .transpose()?;
    let key = fields
        .remove("command_key")
        .and_then(|value| value.as_str().map(str::to_owned))
        .ok_or_else(|| fault(400, "invalid_command_key"))?;
    key_valid(&key)?;
    let current = store.database().schedule_publication(&id)?;
    let mut input: PublishInput = serde_json::from_str(&current)?;
    input.instructions = instructions;
    if let Some(title) = title {
        input.title = title;
    }
    if let Some(acceptance) = acceptance {
        input.acceptance = acceptance;
    }
    input.validate()?;
    let reference = ant3_core::board::task_reference(&input.instructions).map(|(id, _)| id);
    let context = store.database().schedule_context(
        &id,
        reference,
        ant3_core::limits::CONVERSATION_RECENT_TURNS,
        ant3_core::limits::CONVERSATION_OLDER_EXCERPTS,
    )?;
    let mut fingerprint_fields = original
        .as_object()
        .cloned()
        .ok_or_else(|| fault(400, "invalid_schedule_change"))?;
    fingerprint_fields.remove("command_key");
    let fingerprint = Value::Object(fingerprint_fields).to_string();
    let publication = serde_json::to_string(&input)?;
    let scope = format!("platform.schedule.change:{scope_root}:{turn}");
    store.database().update_schedule_instructions_command(
        ant3_storage::repositories::schedules::UpdateScheduleInstructionsCommand {
            scope: &scope,
            key: &key,
            fingerprint: &fingerprint,
            task: &id,
            title: &input.title,
            instructions: &input.instructions,
            acceptance: &input.acceptance,
            publication: &publication,
            context: context.as_deref(),
            reminder,
            at: now(),
        },
    )?;
    schedules::list_storage(store, Some(&id))
}

fn cancel_schedule_storage(
    store: &Store,
    args: Value,
    scope_root: &str,
    turn: i64,
) -> PResult<Value> {
    let mut fields = args
        .as_object()
        .cloned()
        .ok_or_else(|| fault(400, "invalid_schedule_change"))?;
    if fields.get("action").and_then(Value::as_str) != Some("cancel")
        || fields
            .keys()
            .any(|key| !matches!(key.as_str(), "action" | "id" | "command_key"))
    {
        return Err(fault(400, "invalid_schedule_change"));
    }
    let id = fields
        .get("id")
        .and_then(Value::as_str)
        .ok_or_else(|| fault(400, "invalid_schedule_change"))?
        .to_owned();
    let key = fields
        .remove("command_key")
        .and_then(|value| value.as_str().map(str::to_owned))
        .ok_or_else(|| fault(400, "invalid_command_key"))?;
    key_valid(&key)?;
    let fingerprint = Value::Object(fields).to_string();
    let scope = format!("platform.schedule.change:{scope_root}:{turn}");
    store.database().cancel_schedule_command(
        ant3_storage::repositories::board_transitions::CancelScheduleCommand {
            scope: &scope,
            key: &key,
            fingerprint: &fingerprint,
            task: &id,
            reason: "operator_cancelled",
            at: now(),
            unknown_cost: store.settings_config()?.energy.unknown_cost,
        },
    )
}

fn create_schedule_storage(store: &Store, args: Value) -> PResult<Value> {
    let mut fields = args
        .as_object()
        .cloned()
        .ok_or_else(|| fault(400, "invalid_schedule_change"))?;
    if fields.get("action").and_then(Value::as_str) != Some("create")
        || fields
            .keys()
            .any(|key| !matches!(
                key.as_str(),
                "action" | "title" | "instructions" | "acceptance" | "rule" | "reminder" | "command_key"
            ))
    {
        return Err(fault(400, "invalid_schedule_change"));
    }
    let instructions = fields
        .remove("instructions")
        .and_then(|value| value.as_str().map(str::to_owned))
        .ok_or_else(|| fault(400, "invalid_schedule_change"))?;
    let title = fields
        .remove("title")
        .and_then(|value| value.as_str().map(str::to_owned))
        .unwrap_or_default();
    let acceptance = fields
        .remove("acceptance")
        .and_then(|value| value.as_str().map(str::to_owned))
        .unwrap_or_else(|| "完成指定任务并报告结果及未完成项".into());
    let rule = fields
        .remove("rule")
        .map(serde_json::from_value::<schedules::Schedule>)
        .transpose()?
        .ok_or_else(|| fault(400, "invalid_schedule_change"))?;
    let reminder = fields
        .remove("reminder")
        .and_then(|value| value.as_bool())
        .unwrap_or(false);
    let key = fields
        .remove("command_key")
        .and_then(|value| value.as_str().map(str::to_owned))
        .ok_or_else(|| fault(400, "invalid_command_key"))?;
    key_valid(&key)?;
    let mut publication = PublishInput {
        title,
        instructions,
        acceptance,
        verification: None,
        energy_budget: None,
    };
    if publication.title.is_empty() {
        publication.title = publication.automatic_title(None);
    }
    publication.validate()?;
    store.schedule_board_task_with_reminder(&publication, &rule, &key, reminder)
}

fn manage(
    tx: &Transaction<'_>,
    root: &str,
    name: &str,
    mut args: Value,
    direct: bool,
) -> PResult<Value> {
    if name.starts_with("platform.schedule.") {
        ant3_storage::repositories::plugin_state::require_enabled(tx)?;
    }
    if name == "platform.schedule.list" {
        return schedules::list(tx, args["id"].as_str());
    }
    let key = args
        .as_object_mut()
        .and_then(|obj| obj.remove("command_key"))
        .ok_or_else(|| fault(400, "invalid_command_key"))?;
    let key = key.as_str().unwrap_or_default();
    key_valid(key)?;
    let turn = if direct {
        0
    } else {
        ant3_storage::repositories::board_transitions::current_turn(tx, root)?
    };
    let scope = format!("{name}:{root}:{turn}");
    let fingerprint = args.to_string();
    if let Some(value) = replay(tx, &scope, key, &fingerprint)? {
        return Ok(value);
    }
    let value = match name {
        "platform.schedule.change" => schedules::change(tx, args)?,
        _ => return Err(fault(400, "unknown_tool")),
    };
    receipt(tx, &scope, key, &fingerprint, value)
}

impl Store {
    pub fn execute_automation(&self, run: &str, name: &str, args: Value) -> PResult<Value> {
        if matches!(name, "platform.skill.list" | "platform.skill.save") {
            let Some((root, turn)) = self.database().skill_context(run)? else {
                return Err(fault(403, "board_claim_required"));
            };
            return match name {
                "platform.skill.list" => skill_list_storage(self, args["name"].as_str()),
                "platform.skill.save" => save_direct(self, args, &root, turn),
                _ => unreachable!(),
            };
        }
        if self.database().direct_run_active(run)? {
            return Err(fault(403, "board_claim_required"));
        }
        if let Some((root, turn)) = self.database().board_skill_context(run)? {
            return match name {
                "platform.schedule.change" if args["action"].as_str() == Some("create") => {
                    create_schedule_storage(self, args)
                }
                "platform.schedule.list" => schedules::list_storage(
                    self,
                    args["id"].as_str(),
                ),
                "platform.schedule.change" if args["action"].as_str() == Some("pause") => {
                    pause_schedule_storage(self, args, &root, turn)
                }
                "platform.schedule.change" if args["action"].as_str() == Some("resume") => {
                    resume_schedule_storage(self, args, &root, turn)
                }
                "platform.schedule.change"
                    if args["action"].as_str() == Some("update")
                        && args["reminder"].is_boolean()
                        && args["title"].is_null()
                        && args["instructions"].is_null()
                        && args["acceptance"].is_null()
                        && args["rule"].is_null() =>
                {
                    update_schedule_reminder_storage(self, args, &root, turn)
                }
                "platform.schedule.change"
                    if args["action"].as_str() == Some("update")
                        && args["instructions"].is_null()
                        && args["rule"].is_null()
                        && (args["title"].is_string()
                            || args["acceptance"].is_string()
                            || args["reminder"].is_boolean()) =>
                {
                    update_schedule_fields_storage(self, args, &root, turn)
                }
                "platform.schedule.change"
                    if args["action"].as_str() == Some("update")
                        && args["instructions"].is_string()
                        && args["rule"].is_null() =>
                {
                    update_schedule_instructions_storage(self, args, &root, turn)
                }
                "platform.schedule.change"
                    if args["action"].as_str() == Some("update")
                        && args["rule"].is_object() =>
                {
                    update_schedule_rule_storage(self, args, &root, turn)
                }
                "platform.schedule.change" if args["action"].as_str() == Some("cancel") => {
                    cancel_schedule_storage(self, args, &root, turn)
                }
                _ => self.board_transaction(|tx| manage(tx, &root, name, args, false)),
            };
        }
        self.board_transaction(|tx| {
        if ant3_storage::repositories::direct::active_run_tx(tx, run)? {
            return Err(fault(403, "board_claim_required"));
        }
        let scope = active_scope(tx, run)?;
        let root = scope["root_id"]
            .as_str()
            .ok_or_else(|| fault(403, "board_claim_required"))?;
        if scope["claimed_task_id"] != root
            || ant3_storage::repositories::board_transitions::was_scheduled(tx, root)?
        {
            return Err(fault(403, "user_root_required"));
        }
        manage(tx, root, name, args, false)
    })
}

}
