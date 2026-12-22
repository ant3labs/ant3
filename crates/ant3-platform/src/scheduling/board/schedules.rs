use super::*;
use chrono::{DateTime, Datelike, NaiveTime, TimeZone, Utc};
use chrono_tz::Tz;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Calendar {
    time: String,
    timezone: String,
    weekdays: Vec<u32>,
}

impl Calendar {
    pub(super) fn next(&self, after: i64) -> PResult<i64> {
        let invalid = || fault(400, "invalid_task_calendar");
        let zone = self.timezone.parse::<Tz>().map_err(|_| invalid())?;
        let time = NaiveTime::parse_from_str(&self.time, "%H:%M").map_err(|_| invalid())?;
        if self.weekdays.is_empty()
            || self.weekdays.len() > 7
            || self.weekdays.iter().any(|d| !(1..=7).contains(d))
        {
            return Err(invalid());
        }
        let mut day = DateTime::from_timestamp_millis(after)
            .ok_or_else(invalid)?
            .with_timezone(&zone)
            .date_naive();
        // Skip nonexistent local times. During a fall-back run only at the first occurrence.
        for _ in 0..15 {
            if self.weekdays.contains(&day.weekday().number_from_monday())
                && let Some(at) = zone.from_local_datetime(&day.and_time(time)).earliest()
                && at.timestamp_millis() > after
            {
                return Ok(at.timestamp_millis());
            }
            day = day.succ_opt().ok_or_else(invalid)?;
        }
        Err(invalid())
    }
}

const MAX_SCHEDULES: usize = 100;
const MAX_INTERVAL_MS: i64 = 366 * 24 * 60 * 60 * 1000;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum Schedule {
    #[serde(alias = "after_ms")]
    After(i64),
    #[serde(alias = "every_ms")]
    Every(i64),
    #[serde(alias = "at")]
    At(String),
    #[serde(alias = "file")]
    File(String),
    #[serde(alias = "calendar")]
    Calendar(Calendar),
}

impl Schedule {
    pub fn from_message(text: &str) -> PResult<Option<(Self, &str)>> {
        let Some(message) = text.trim().strip_prefix("定时 ") else {
            return Ok(None);
        };
        // Only intercept the legacy command grammar. Calendar phrases are
        // intent for the scheduling skill and must reach the conversation.
        if [
            "每天",
            "每周",
            "每个",
            "每月",
            "工作日",
            "明天",
            "今天",
            "提醒",
        ]
        .iter()
        .any(|prefix| message.trim_start().starts_with(prefix))
        {
            return Ok(None);
        }
        let invalid = || fault(400, "invalid_task_schedule");
        if let Some(rest) = message.strip_prefix("文件变化 ") {
            let (path, instructions) = if let Some(quoted) = rest.trim().strip_prefix('"') {
                quoted.split_once('"').ok_or_else(invalid)?
            } else {
                rest.trim()
                    .split_once(char::is_whitespace)
                    .ok_or_else(invalid)?
            };
            if path.is_empty() || instructions.trim().is_empty() {
                return Err(invalid());
            }
            return Ok(Some((Self::File(path.into()), instructions.trim())));
        }
        let (time, instructions) = message
            .trim()
            .split_once(char::is_whitespace)
            .ok_or_else(invalid)?;
        let instructions = instructions.trim();
        if instructions.is_empty() {
            return Err(invalid());
        }
        if time.contains('T')
            && (time.ends_with('Z')
                || time
                    .get(10..)
                    .is_some_and(|suffix| suffix.contains(['+', '-'])))
        {
            return Ok(Some((Self::At(time.into()), instructions)));
        }
        let (repeat, duration) = if let Some(duration) = time.strip_prefix('每') {
            (true, duration)
        } else {
            (false, time.strip_suffix('后').ok_or_else(invalid)?)
        };
        let (value, factor) = [
            ("秒", 1000),
            ("分钟", 60_000),
            ("小时", 3_600_000),
            ("天", 86_400_000),
        ]
        .into_iter()
        .find_map(|(unit, factor)| duration.strip_suffix(unit).map(|value| (value, factor)))
        .ok_or_else(invalid)?;
        let milliseconds = value
            .parse::<i64>()
            .ok()
            .and_then(|value| value.checked_mul(factor))
            .filter(|value| (1..=MAX_INTERVAL_MS).contains(value))
            .ok_or_else(invalid)?;
        Ok(Some((
            if repeat {
                Self::Every(milliseconds)
            } else {
                Self::After(milliseconds)
            },
            instructions,
        )))
    }
}

// Only watch existing regular files in explicitly registered folders. Never
// follow a replacement symlink or interpret an unavailable volume as a change.
pub(crate) fn version(path: &str) -> Option<String> {
    let path = std::path::Path::new(path);
    if !path.is_absolute() || path.canonicalize().ok()? != path {
        return None;
    }
    let meta = path.symlink_metadata().ok()?;
    if !meta.is_file() {
        return None;
    }
    let modified = meta
        .modified()
        .ok()?
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?;
    Some(format!("{}:{}", meta.len(), modified.as_nanos()))
}

impl Schedule {
    pub(crate) fn timing(&self, at: i64) -> PResult<(i64, Option<i64>, Option<String>)> {
        let invalid = || fault(400, "invalid_task_schedule");
        let (due, interval, calendar) = match self {
            Self::After(ms) | Self::Every(ms) => (
                at.checked_add(*ms).ok_or_else(invalid)?,
                matches!(self, Self::Every(_)).then_some(*ms),
                None,
            ),
            Self::At(value) => (
                DateTime::parse_from_rfc3339(value)
                    .map_err(|_| invalid())?
                    .timestamp_millis(),
                None,
                None,
            ),
            Self::Calendar(rule) => (rule.next(at)?, None, Some(serde_json::to_string(rule)?)),
            Self::File(_) => (at + 1000, Some(1000), None),
        };
        if due <= at || due - at > MAX_INTERVAL_MS {
            return Err(invalid());
        }
        Ok((due, interval, calendar))
    }
    fn apply(&self, tx: &Transaction<'_>, id: &str, publication: &PublishInput) -> PResult<()> {
        let (due, interval, calendar) = self.timing(now())?;
        ant3_storage::repositories::schedules::upsert_schedule(
            tx, id, due, interval, &serde_json::to_string(publication)?, calendar.as_deref(),
        )?;
        ant3_storage::repositories::schedules::clear_file_watch(tx, id)?;
        if let Self::File(path) = self {
            let invalid = || fault(400, "watch_registered_file_required");
            let folder = ant3_storage::repositories::schedules::folder_for_path(tx, path)?
                .ok_or_else(invalid)?;
            let stamp = version(path).ok_or_else(invalid)?;
            ant3_storage::repositories::schedules::insert_file_watch(tx, id, &folder, path, &stamp)?;
        }
        Ok(())
    }
}

fn create(
    tx: &Transaction<'_>,
    publication: &PublishInput,
    schedule: &Schedule,
) -> PResult<String> {
    ant3_storage::repositories::plugin_state::require_enabled(tx)?;
    publication.validate()?;
    let count = ant3_storage::repositories::schedules::schedule_count(tx)?;
    if count >= MAX_SCHEDULES {
        return Err(fault(409, "board_schedule_limit"));
    }
    let id = new_id();
    insert_task(tx, &id, &id, None, publication, 0, None)?;
    ant3_storage::repositories::schedules::mark_scheduled(tx, &id)?;
    schedule.apply(tx, &id, publication)?;
    conversation::freeze(tx, &id, &publication.instructions)?;
    let (due_at, interval_ms) = ant3_storage::repositories::schedules::schedule_timing(tx, &id)?;
    let body = json!({"due_at": due_at, "interval_ms": interval_ms});
    event(tx, "board.task_scheduled", &id, body)?;
    Ok(id)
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
        key_valid(key)?;
        let fingerprint = serde_json::to_string(&(publication, schedule))?;
        publication.validate()?;
        let at = now();
        let (due, interval, calendar) = schedule.timing(at)?;
        let settings = self.settings_config()?;
        let review_level = ant3_core::scheduling::board::root_review_level(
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
                let version = version(path)
                    .ok_or_else(|| fault(400, "watch_registered_file_required"))?;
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
                reference_task: ant3_core::board::task_reference(&publication.instructions)
                    .map(|(id, _)| id),
                recent_turns: ant3_core::limits::CONVERSATION_RECENT_TURNS,
                older_turns: ant3_core::limits::CONVERSATION_OLDER_EXCERPTS,
                command_key: key,
                fingerprint: &fingerprint,
                at,
                max_schedules: MAX_SCHEDULES,
                reminder,
            },
        )?;
        self.board_task(&id)
    }

    pub fn release_due_board_tasks(&self, at: i64) -> PResult<usize> {
        if !self.core_enabled()? {return Ok(0);}
        let samples = self.database().watched_schedule_samples(at)?;
        let checks: Vec<_> = samples
            .into_iter()
            .map(|(id, path)| (id, version(&path)))
            .collect();
        let room = ant3_core::limits::BOARD_ACTIVE_ROOTS
            .saturating_sub(self.database().active_root_count()?);
        if room == 0 {
            return Ok(0);
        }
        let rows = self
            .database()
            .due_schedule_rows(at, room.min(8))?;
        let settings = self.settings_config()?;
        let actions = rows
            .into_iter()
            .map(|(schedule_id, due_at, interval, publication, calendar, reminder)| {
                let next_due = match (calendar.as_ref(), interval) {
                    (Some(rule), _) => Some(serde_json::from_str::<Calendar>(rule)?.next(at)?),
                    (_, Some(interval)) => Some(at - (at - due_at) % interval + interval),
                    _ => None,
                };
                let (task_id, fields) = if next_due.is_some() {
                    let publication: PublishInput = serde_json::from_str(&publication)?;
                    let review_level = ant3_core::scheduling::board::root_review_level(
                        settings.collaboration,
                        settings.review_level,
                        &publication,
                    )?;
                    let verification = publication
                        .verification
                        .as_ref()
                        .map(serde_json::to_string)
                        .transpose()?;
                    let reference_task = ant3_core::board::task_reference(&publication.instructions)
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
                            json!(review_level)
                                .as_str()
                                .unwrap_or_default()
                                .to_owned(),
                            verification,
                            publication.energy_budget.unwrap_or(settings.energy.default_budget),
                            reference_task,
                            publication_body,
                        ),
                    )
                } else {
                    (
                        schedule_id.clone(),
                        (String::new(), String::new(), String::new(), false, String::new(), None, 0, None, String::new()),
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
                    recent_turns: ant3_core::limits::CONVERSATION_RECENT_TURNS,
                    older_turns: ant3_core::limits::CONVERSATION_OLDER_EXCERPTS,
                })
            })
            .collect::<PResult<Vec<_>>>()?;
        self.database().release_due_schedules(checks, actions, at)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Change {
    action: String,
    id: Option<String>,
    title: Option<String>,
    instructions: Option<String>,
    acceptance: Option<String>,
    rule: Option<Schedule>,
    reminder: Option<bool>,
}

fn describe(tx: &Transaction<'_>, id: &str, detail: bool) -> PResult<Value> {
    let (due, interval, calendar, paused, file, title, last_task_id, reminder) =
        ant3_storage::repositories::schedules::schedule_record(tx, id)?
            .ok_or_else(|| fault(404, "schedule_not_found"))?;
    let at = DateTime::<Utc>::from_timestamp_millis(due).map(|value| value.to_rfc3339());
    let rule = if let Some(path) = file.as_ref() {
        json!({"file": path})
    } else if let Some(rule) = calendar {
        json!({"calendar": serde_json::from_str::<Value>(&rule).unwrap_or_default()})
    } else if let Some(ms) = interval {
        json!({"every_ms": ms})
    } else {
        json!({"at": at})
    };
    let mut value = json!({"id":id,"title":title,"paused":paused,"reminder":reminder,"rule":rule,
        "next_at":if paused || file.is_some(){None}else{at},"last_task_id":last_task_id});
    if detail {
        let task = task(tx, id)?;
        value["instructions"] = task["instructions"].clone();
        value["acceptance"] = task["acceptance"].clone();
    }
    Ok(value)
}

pub(super) fn list(tx: &Transaction<'_>, id: Option<&str>) -> PResult<Value> {
    if let Some(id) = id {
        return describe(tx, id, true);
    }
    let items = ant3_storage::repositories::schedules::scheduled_ids(tx)?
        .into_iter()
        .map(|id| describe(tx, &id, false))
        .collect::<PResult<Vec<_>>>()?;
    Ok(json!({"now":DateTime::<Utc>::from_timestamp_millis(now()).unwrap().to_rfc3339(),"timezone":iana_time_zone::get_timezone().ok(),"items":items}))
}

fn describe_storage_record(
    id: &str,
    record: ant3_storage::repositories::schedules::ScheduleRecord,
    details: Option<(String, String)>,
) -> Value {
    let (due, interval, calendar, paused, file, title, last_task_id, reminder) = record;
    let at = DateTime::<Utc>::from_timestamp_millis(due).map(|value| value.to_rfc3339());
    let rule = if let Some(ref path) = file {
        json!({"file":path})
    } else if let Some(rule) = calendar {
        json!({"calendar":serde_json::from_str::<Value>(&rule).unwrap_or_default()})
    } else if let Some(ms) = interval {
        json!({"every_ms":ms})
    } else {
        json!({"at":at})
    };
    let mut value = json!({"id":id,"title":title,"paused":paused,"reminder":reminder,"rule":rule,
        "next_at":if paused || file.is_some(){None}else{at},"last_task_id":last_task_id});
    if let Some((instructions, acceptance)) = details {
        value["instructions"] = json!(instructions);
        value["acceptance"] = json!(acceptance);
    }
    value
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
    Ok(json!({
        "now":DateTime::<Utc>::from_timestamp_millis(now()).unwrap().to_rfc3339(),
        "timezone":iana_time_zone::get_timezone().ok(),
        "items":items
    }))
}

pub(super) fn change(tx: &Transaction<'_>, args: Value) -> PResult<Value> {
    let invalid = || fault(400, "invalid_schedule_change");
    let Change {
        action,
        id,
        title,
        instructions,
        acceptance,
        rule,
        reminder,
    } = serde_json::from_value(args).map_err(|_| invalid())?;
    if matches!(rule,Some(Schedule::After(ms)|Schedule::Every(ms)) if ms<1000) {
        return Err(invalid());
    }
    if action == "create" && id.is_none() {
        let mut publication = PublishInput {
            title: title.unwrap_or_default(),
            instructions: instructions.ok_or_else(invalid)?,
            acceptance: acceptance.unwrap_or_else(|| "完成指定任务并报告结果及未完成项".into()),
            verification: None,
            energy_budget: None,
        };
        if publication.title.is_empty() {
            publication.title = publication.automatic_title(None)
        }
        let id = create(tx, &publication, &rule.ok_or_else(invalid)?)?;
        if reminder == Some(true) {
            ant3_storage::repositories::schedules::set_schedule_reminder(tx, &id, true)?;
        }
        return describe(tx, &id, false);
    }
    let id = id.ok_or_else(invalid)?;
    let before = describe(tx, &id, false)?;
    let changes = reminder.is_some()
        || rule.is_some()
        || title.is_some()
        || instructions.is_some()
        || acceptance.is_some();
    if changes != (action == "update") {
        return Err(invalid());
    }
    match action.as_str() {
        "cancel" => {
            cancel_descendants(tx, &id, "operator_cancelled")?;
            return Ok(json!({"id":id,"state":"cancelled"}));
        }
        "pause" | "resume" => {
            let paused = action == "pause";
            if !paused && before["paused"] == true {
                let at = now();
                let due = ant3_storage::repositories::schedules::schedule_due(tx, &id)?;
                if due <= at {
                    let next = match serde_json::from_value::<Schedule>(before["rule"].clone())? {
                        Schedule::Calendar(rule) => rule.next(at)?,
                        Schedule::Every(ms) => at - (at - due) % ms + ms,
                        Schedule::File(_) => at,
                        _ => return Err(fault(409, "expired_schedule_update_time_first")),
                    };
                    ant3_storage::repositories::schedules::set_schedule_due(tx, &id, next)?;
                }
            }
            ant3_storage::repositories::schedules::set_schedule_paused(tx, &id, paused)?;
        }
        "update" => {
            if let Some(flag) = reminder {
                ant3_storage::repositories::schedules::set_schedule_reminder(tx, &id, flag)?;
            }
            let data = ant3_storage::repositories::schedules::schedule_publication(tx, &id)?;
            let mut input: PublishInput = serde_json::from_str(&data)?;
            if let Some(v) = title {
                input.title = v
            }
            if let Some(v) = acceptance {
                input.acceptance = v
            }
            if let Some(v) = instructions {
                input.instructions = v;
                ant3_storage::repositories::schedules::clear_conversation_context(tx, &id)?;
                conversation::freeze(tx, &id, &input.instructions)?;
            }
            input.validate()?;
            ant3_storage::repositories::schedules::set_task_publication_fields(
                tx, &id, &input.title, &input.instructions, &input.acceptance,
            )?;
            if let Some(rule) = rule {
                rule.apply(tx, &id, &input)?
            } else {
                ant3_storage::repositories::schedules::set_schedule_publication(
                    tx, &id, &serde_json::to_string(&input)?,
                )?;
            }
        }
        _ => return Err(invalid()),
    }
    let result = describe(tx, &id, false)?;
    event(
        tx,
        "board.schedule_changed",
        &id,
        json!({"action":action,"schedule":result}),
    )?;
    Ok(result)
}

impl Store {
    pub fn complete_reminder(&self, id: &str) -> PResult<Value> {
        self.database().complete_reminder(id, now())?;
        self.board_task(id)
    }
}

// Clients can arm a bounded number of upcoming alerts even when backgrounded.
// File watches have a poll deadline, never a predicted notification time.
pub(super) fn project(tx: &Transaction<'_>, id: &str, task: &mut Value) -> PResult<()> {
    if task["state"]=="scheduled" {
        let (due,interval,calendar,paused,watch,reminder) =
            ant3_storage::repositories::schedules::schedule_projection(tx, id)?;
        // Clients can browse arbitrarily far ahead using the rule. Keep the
        // notification queue finite and never publish the watched file path.
        let calendar: Option<Calendar> = calendar.as_deref().map(serde_json::from_str).transpose()?;
        task["schedule_rule"] = if watch {
            json!({"file_watch": true})
        } else if let Some(rule) = &calendar {
            json!({"calendar": rule})
        } else if let Some(ms) = interval {
            json!({"every_ms": ms})
        } else {
            json!({"at": due})
        };
        task["schedule_paused"]=json!(paused);
        task["reminder"]=json!(reminder);
        if !paused {
            task["scheduled_at"]=json!(due);
            if !watch {
                let mut dates=vec![due];
                for _ in 1..8 {
                    let last=*dates.last().unwrap();
                    if let Some(rule)=&calendar {dates.push(rule.next(last)?)}
                    else if let Some(ms)=interval {dates.push(last+ms)}
                    else {break}
                }
                task["notification_dates"]=json!(dates);
            }
        }
    } else if task["parent_id"].is_null() && let Some((schedule,due,at,reminder)) =
        ant3_storage::repositories::schedules::schedule_fire_record(tx, id)? {
        task["schedule_id"]=json!(schedule);
        task["schedule_due_at"]=json!(due);
        task["schedule_fired_at"]=json!(at);
        task["reminder_completed_at"] = task["result"]["reminder_completed_at"].clone();
        task["reminder"]=json!(reminder);
    }
    Ok(())
}
