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
    fn next(&self, after: i64) -> PResult<i64> {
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
fn version(path: &str) -> Option<String> {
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
    fn timing(&self, at: i64) -> PResult<(i64, Option<i64>, Option<String>)> {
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
        tx.execute("INSERT INTO board_schedules(task_id,due_at,interval_ms,publication) VALUES(?,?,?,?)
                    ON CONFLICT(task_id) DO UPDATE SET due_at=excluded.due_at,interval_ms=excluded.interval_ms,publication=excluded.publication",
                    params![id,due,interval,serde_json::to_string(publication)?])?;
        tx.execute(
            "INSERT INTO board_schedule_options(task_id,calendar) VALUES(?,?)
                    ON CONFLICT(task_id) DO UPDATE SET calendar=excluded.calendar",
            params![id, calendar],
        )?;
        tx.execute("DELETE FROM board_file_watches WHERE task_id=?", [id])?;
        if let Self::File(path) = self {
            let invalid = || fault(400, "watch_registered_file_required");
            let mut stmt = tx.prepare("SELECT id,path FROM colony_environment_folders")?;
            let mut folders = stmt.query([])?;
            let folder = loop {
                let row = folders.next()?.ok_or_else(invalid)?;
                if std::path::Path::new(path).starts_with(row.get::<_, String>(1)?) {
                    break row.get::<_, String>(0)?;
                }
            };
            let stamp = version(path).ok_or_else(invalid)?;
            tx.execute(
                "INSERT INTO board_file_watches(task_id,folder_id,path,version) VALUES(?,?,?,?)",
                params![id, folder, path, stamp],
            )?;
        }
        Ok(())
    }
}

fn create(
    tx: &Transaction<'_>,
    publication: &PublishInput,
    schedule: &Schedule,
) -> PResult<String> {
    publication.validate()?;
    let count: usize =
        tx.query_row("SELECT count(*) FROM board_schedules", [], |row| row.get(0))?;
    if count >= MAX_SCHEDULES {
        return Err(fault(409, "board_schedule_limit"));
    }
    let id = new_id();
    insert_task(tx, &id, &id, None, publication, 0, None)?;
    tx.execute("UPDATE board_tasks SET state='scheduled' WHERE id=?", [&id])?;
    schedule.apply(tx, &id, publication)?;
    conversation::freeze(tx, &id, &publication.instructions)?;
    let body = tx.query_row(
        "SELECT due_at,interval_ms FROM board_schedules WHERE task_id=?",
        [&id],
        |r| Ok(json!({"due_at":r.get::<_,i64>(0)?,"interval_ms":r.get::<_,Option<i64>>(1)?})),
    )?;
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
        key_valid(key)?;
        let fingerprint = serde_json::to_string(&(publication, schedule))?;
        self.board_transaction(|tx| {
            if let Some(prior) = replay(tx, "schedule", key, &fingerprint)? {
                return task(
                    tx,
                    prior["id"]
                        .as_str()
                        .ok_or_else(|| fault(500, "invalid_schedule_receipt"))?,
                );
            }
            let id = create(tx, publication, schedule)?;
            receipt(tx, "schedule", key, &fingerprint, json!({"id":id}))?;
            task(tx, &id)
        })
    }

    pub fn release_due_board_tasks(&self, at: i64) -> PResult<usize> {
        let samples = {
            let connection = self.lock()?;
            let mut stmt=connection.prepare(
                "SELECT w.task_id,w.path FROM board_file_watches w
                 JOIN board_schedules s ON s.task_id=w.task_id
                 JOIN colony_environment_folders f ON f.id=w.folder_id
                 LEFT JOIN board_schedule_options o ON o.task_id=s.task_id
                 WHERE coalesce(o.paused,0)=0 AND w.checked_at<=? AND s.due_at<=? ORDER BY w.checked_at LIMIT 16")?;
            stmt.query_map(params![at - 1000, at], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            })?
            .collect::<Result<Vec<_>, _>>()?
        };
        let versions: Vec<_> = samples
            .into_iter()
            .map(|(id, path)| (id, version(&path)))
            .collect();
        self.board_transaction(|tx| {
            for (id, stamp) in &versions {
                tx.execute("UPDATE board_file_watches SET checked_at=?1,
                    changed_at=CASE WHEN ?2 IS NULL OR version=?2 THEN NULL
                                    WHEN candidate IS ?2 THEN changed_at ELSE ?1 END,
                    candidate=CASE WHEN version=?2 THEN NULL ELSE ?2 END
                    WHERE task_id=?3 AND checked_at<?1",params![at,stamp,id])?;
            }
            let room = crate::limits::BOARD_ACTIVE_ROOTS.saturating_sub(active_root_count(tx)?);
            if room == 0 {
                return Ok(0);
            }
            let mut statement = tx.prepare(
                "SELECT s.task_id,s.due_at,s.interval_ms,s.publication,o.calendar,coalesce(o.reminder,0) FROM board_schedules s
                 LEFT JOIN board_tasks last ON last.id=s.last_task_id
                 LEFT JOIN board_file_watches w ON w.task_id=s.task_id
                 LEFT JOIN colony_environment_folders f ON f.id=w.folder_id
                 LEFT JOIN board_schedule_options o ON o.task_id=s.task_id
                 WHERE coalesce(o.paused,0)=0 AND s.due_at<=? AND (w.task_id IS NULL OR
                    (w.checked_at=?1 AND w.changed_at<=?1-1000 AND f.id IS NOT NULL))
                   AND (last.id IS NULL OR last.state NOT IN ('pending','running','waiting'))
                 ORDER BY s.due_at,s.task_id LIMIT ?",
            )?;
            let rows = statement.query_map(params![at, room.min(8)], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?, row.get::<_, Option<i64>>(2)?, row.get::<_, String>(3)?,row.get::<_, Option<String>>(4)?,row.get::<_,bool>(5)?))
            })?.collect::<Result<Vec<_>, _>>()?;
            drop(statement);
            for (schedule_id, due_at, interval, publication, calendar, reminder) in &rows {
                let next=match (calendar,interval) {
                    (Some(rule),_)=>Some(serde_json::from_str::<Calendar>(rule)?.next(at)?),
                    (_,Some(interval))=>Some(at - (at - due_at) % interval + interval),
                    _=>None
                };
                let fired = if let Some(next_due) = next {
                    let publication: PublishInput = serde_json::from_str(publication)?;
                    let task_id = new_id();
                    insert_task(tx, &task_id, &task_id, None, &publication, 0, None)?;
                    conversation::freeze(tx, &task_id, &publication.instructions)?;
                    tx.execute("UPDATE board_file_watches SET version=candidate,candidate=NULL,changed_at=NULL
                        WHERE task_id=? AND candidate IS NOT NULL",[schedule_id])?;
                    tx.execute(
                        "UPDATE board_schedules SET due_at=?,last_task_id=? WHERE task_id=?",
                        params![next_due, task_id, schedule_id],
                    )?;
                    task_id
                } else {
                    tx.execute("UPDATE board_tasks SET state='pending' WHERE id=? AND state='scheduled'", [schedule_id])?;
                    tx.execute("DELETE FROM board_schedules WHERE task_id=?", [schedule_id])?;
                    schedule_id.clone()
                };
                tx.execute("INSERT INTO board_schedule_fires(task_id,schedule_id,due_at,fired_at,reminder) VALUES(?,?,?,?,?)",
                    params![fired,schedule_id,due_at,at,reminder])?;
                if *reminder {
                    // Delivery is deterministic. Do not send a personal reminder to a model.
                    tx.execute("UPDATE board_tasks SET result=json_object('output',instructions,'completion_kind','reply') WHERE id=?", [&fired])?;
                    settle(tx,&fired,"completed",None)?;
                }
                event(tx, "board.schedule_fired", &fired, json!({"schedule_id":schedule_id,"due_at":due_at}))?;
            }
            Ok(rows.len())
        })
    }
}

#[test]
fn watch_is_scoped_and_coalesces_edits() {
    let store = Store::memory().unwrap();
    let root = std::env::temp_dir().canonicalize().unwrap().join(new_id());
    std::fs::create_dir(&root).unwrap();
    let file = root.join("sample file");
    std::fs::write(&file, "a").unwrap();
    let input = PublishInput {
        title: "watch".into(),
        instructions: "check".into(),
        acceptance: "ok".into(),
        verification: None,
        energy_budget: None,
    };
    let text = format!("定时 文件变化 \"{}\" check", file.display());
    let (schedule, _) = Schedule::from_message(&text).unwrap().unwrap();
    assert!(
        store
            .schedule_board_task(&input, &schedule, "watch")
            .is_err()
    );
    store
        .register_colony_folders(vec![root.display().to_string()])
        .unwrap();
    let task = store
        .schedule_board_task(&input, &schedule, "watch")
        .unwrap();
    assert_eq!(task["schedule_rule"], json!({"file_watch": true}));
    assert!(task["notification_dates"].is_null());
    let due = task["scheduled_at"].as_i64().unwrap();
    assert_eq!(store.release_due_board_tasks(due).unwrap(), 0);
    std::fs::write(&file, "ab").unwrap();
    assert_eq!(store.release_due_board_tasks(due + 1000).unwrap(), 0);
    std::fs::write(&file, "abc").unwrap();
    assert_eq!(store.release_due_board_tasks(due + 2000).unwrap(), 0);
    assert_eq!(store.release_due_board_tasks(due + 3000).unwrap(), 1);
    assert_eq!(store.release_due_board_tasks(due + 4000).unwrap(), 0);
    store
        .cancel_board_task(task["id"].as_str().unwrap())
        .unwrap();
    std::fs::remove_dir_all(root).unwrap();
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
    let mut value=tx.query_row(
        "SELECT s.due_at,s.interval_ms,o.calendar,coalesce(o.paused,0),w.path,t.title,s.last_task_id,coalesce(o.reminder,0)
         FROM board_schedules s JOIN board_tasks t ON t.id=s.task_id
         LEFT JOIN board_schedule_options o ON o.task_id=s.task_id
         LEFT JOIN board_file_watches w ON w.task_id=s.task_id WHERE s.task_id=?",
        [id],|r| {
            let due=r.get::<_,i64>(0)?;
            let interval=r.get::<_,Option<i64>>(1)?;
            let calendar=r.get::<_,Option<String>>(2)?;
            let paused=r.get::<_,bool>(3)?;
            let file=r.get::<_,Option<String>>(4)?;
            let at=DateTime::<Utc>::from_timestamp_millis(due).map(|v|v.to_rfc3339());
            let rule=if let Some(path)=file.as_ref(){json!({"file":path})}
                else if let Some(rule)=calendar{json!({"calendar":serde_json::from_str::<Value>(&rule).unwrap_or_default()})}
                else if let Some(ms)=interval{json!({"every_ms":ms})}
                else {json!({"at":at})};
            Ok(json!({"id":id,"title":r.get::<_,String>(5)?,"paused":paused,"reminder":r.get::<_,bool>(7)?,"rule":rule,
                "next_at":if paused || file.is_some(){None}else{at},"last_task_id":r.get::<_,Option<String>>(6)?}))
        }).optional()?.ok_or_else(||fault(404,"schedule_not_found"))?;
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
    let mut stmt = tx.prepare("SELECT task_id FROM board_schedules ORDER BY due_at,task_id")?;
    let items = stmt
        .query_map([], |r| r.get::<_, String>(0))?
        .map(|id| describe(tx, &id?, false))
        .collect::<PResult<Vec<_>>>()?;
    Ok(
        json!({"now":DateTime::<Utc>::from_timestamp_millis(now()).unwrap().to_rfc3339(),"timezone":iana_time_zone::get_timezone().ok(),"items":items}),
    )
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
            tx.execute(
                "UPDATE board_schedule_options SET reminder=1 WHERE task_id=?",
                [&id],
            )?;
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
                let due: i64 = tx.query_row(
                    "SELECT due_at FROM board_schedules WHERE task_id=?",
                    [&id],
                    |r| r.get(0),
                )?;
                if due <= at {
                    let next = match serde_json::from_value::<Schedule>(before["rule"].clone())? {
                        Schedule::Calendar(rule) => rule.next(at)?,
                        Schedule::Every(ms) => at - (at - due) % ms + ms,
                        Schedule::File(_) => at,
                        _ => return Err(fault(409, "expired_schedule_update_time_first")),
                    };
                    tx.execute(
                        "UPDATE board_schedules SET due_at=? WHERE task_id=?",
                        params![next, id],
                    )?;
                }
            }
            tx.execute("INSERT INTO board_schedule_options(task_id,paused) VALUES(?,?) ON CONFLICT(task_id) DO UPDATE SET paused=excluded.paused",params![id,paused])?;
        }
        "update" => {
            if let Some(flag) = reminder {
                tx.execute("INSERT INTO board_schedule_options(task_id,reminder) VALUES(?,?) ON CONFLICT(task_id) DO UPDATE SET reminder=excluded.reminder",params![id,flag])?;
            }
            let data: String = tx.query_row(
                "SELECT publication FROM board_schedules WHERE task_id=?",
                [&id],
                |r| r.get(0),
            )?;
            let mut input: PublishInput = serde_json::from_str(&data)?;
            if let Some(v) = title {
                input.title = v
            }
            if let Some(v) = acceptance {
                input.acceptance = v
            }
            if let Some(v) = instructions {
                input.instructions = v;
                tx.execute(
                    "DELETE FROM board_conversation_context WHERE task_id=?",
                    [&id],
                )?;
                conversation::freeze(tx, &id, &input.instructions)?;
            }
            input.validate()?;
            tx.execute(
                "UPDATE board_tasks SET title=?,instructions=?,acceptance=? WHERE id=?",
                params![input.title, input.instructions, input.acceptance, id],
            )?;
            if let Some(rule) = rule {
                rule.apply(tx, &id, &input)?
            } else {
                tx.execute(
                    "UPDATE board_schedules SET publication=? WHERE task_id=?",
                    params![serde_json::to_string(&input)?, id],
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

#[test]
fn calendar_follows_local_weekdays_and_dst() {
    assert!(
        Schedule::from_message("定时 每天早上九点提醒我开会")
            .unwrap()
            .is_none()
    );
    let stamp = |text: &str| {
        DateTime::parse_from_rfc3339(text)
            .unwrap()
            .timestamp_millis()
    };
    let mut rule = Calendar {
        time: "09:00".into(),
        timezone: "America/New_York".into(),
        weekdays: vec![1, 2, 3, 4, 5],
    };
    assert_eq!(
        rule.next(stamp("2026-03-06T14:00:00Z")).unwrap(),
        stamp("2026-03-09T13:00:00Z")
    );
    rule.weekdays = vec![7];
    rule.time = "02:30".into();
    assert_eq!(
        rule.next(stamp("2026-03-07T14:00:00Z")).unwrap(),
        stamp("2026-03-15T06:30:00Z")
    );
    rule.time = "01:30".into();
    assert_eq!(
        rule.next(stamp("2026-11-01T05:30:00Z")).unwrap(),
        stamp("2026-11-08T06:30:00Z")
    );
    rule.weekdays = vec![0];
    assert!(rule.next(now()).is_err());
}

#[test]
fn legacy_schedule_pauses_resumes_and_does_not_replay_missed_intervals() {
    let store = Store::memory().unwrap();
    let call = |args: Value| store.board_transaction(|tx| change(tx, args));
    let scheduled =
        call(json!({"action":"create","rule":{"every_ms":60000},"instructions":"hello"})).unwrap();
    let id = &scheduled["id"];
    let past = now() - 10000;
    store
        .board_transaction(|tx| {
            tx.execute("DELETE FROM board_schedule_options", [])?;
            tx.execute("UPDATE board_schedules SET due_at=?", [past])?;
            Ok(())
        })
        .unwrap();
    assert_eq!(
        call(json!({"action":"pause","id":id})).unwrap()["paused"],
        true
    );
    assert_eq!(store.release_due_board_tasks(now()).unwrap(), 0);
    assert!(call(json!({"action":"update","id":id,"rule":{"every_ms":-1}})).is_err());
    assert_eq!(
        call(json!({"action":"resume","id":id})).unwrap()["paused"],
        false
    );
    assert_eq!(
        store.board_task(id.as_str().unwrap()).unwrap()["scheduled_at"],
        past + 60000
    );
    assert_eq!(store.release_due_board_tasks(now()).unwrap(), 0);
}

impl Store {
    pub fn complete_reminder(&self, id: &str) -> PResult<Value> {
        self.board_transaction(|tx| {
            let current = task(tx, id)?;
            if current["reminder"] != true || current["schedule_fired_at"].is_null() {
                return Err(fault(409, "not_a_due_reminder"));
            }
            if current["reminder_completed_at"].is_null() {
                tx.execute(
                    "UPDATE board_tasks SET result=json_set(result,'$.reminder_completed_at',?) WHERE id=?",
                    params![now(), id],
                )?;
                event(tx, "board.reminder_completed", id, json!({}))?;
            }
            task(tx, id)
        })
    }
}

// Clients can arm a bounded number of upcoming alerts even when backgrounded.
// File watches have a poll deadline, never a predicted notification time.
pub(super) fn project(tx: &Transaction<'_>, id: &str, task: &mut Value) -> PResult<()> {
    if task["state"]=="scheduled" {
        let (due,interval,calendar,paused,watch,reminder)=tx.query_row(
            "SELECT s.due_at,s.interval_ms,o.calendar,coalesce(o.paused,0),w.task_id IS NOT NULL,coalesce(o.reminder,0)
             FROM board_schedules s LEFT JOIN board_schedule_options o ON o.task_id=s.task_id
             LEFT JOIN board_file_watches w ON w.task_id=s.task_id WHERE s.task_id=?",[id],
             |r|Ok((r.get::<_,i64>(0)?,r.get::<_,Option<i64>>(1)?,r.get::<_,Option<String>>(2)?,r.get::<_,bool>(3)?,r.get::<_,bool>(4)?,r.get::<_,bool>(5)?)))?;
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
    } else if task["parent_id"].is_null() && let Some((schedule,due,at,reminder))=tx.query_row(
        "SELECT schedule_id,due_at,fired_at,reminder FROM board_schedule_fires WHERE task_id=?",[id],
        |r|Ok((r.get::<_,String>(0)?,r.get::<_,i64>(1)?,r.get::<_,i64>(2)?,r.get::<_,bool>(3)?))).optional()? {
        task["schedule_id"]=json!(schedule);
        task["schedule_due_at"]=json!(due);
        task["schedule_fired_at"]=json!(at);
        task["reminder_completed_at"] = task["result"]["reminder_completed_at"].clone();
        task["reminder"]=json!(reminder);
    }
    Ok(())
}

#[test]
fn personal_reminders_create_a_single_todo_without_a_model_run() {
    let store = Store::memory().unwrap();
    for rule in [json!({"after_ms":60000}), json!({"every_ms":60000})] {
        let scheduled=store.board_transaction(|tx|change(tx,json!({"action":"create","title":"开会","instructions":"去开会","reminder":true,"rule":rule}))).unwrap();
        let id = scheduled["id"].as_str().unwrap();
        let plan = store.board_task(id).unwrap();
        let due = plan["scheduled_at"].as_i64().unwrap();
        assert_eq!(plan["notification_dates"][0], due);
        assert_eq!(store.release_due_board_tasks(due).unwrap(), 1);
        assert_eq!(store.release_due_board_tasks(due).unwrap(), 0);
        let snapshot = store.board_snapshot().unwrap();
        let row = snapshot["tasks"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["schedule_id"] == id)
            .unwrap();
        assert_eq!(row["schedule_due_at"], due);
        assert_eq!(row["reminder"], true);
        assert_eq!(row["state"], "completed");
        assert!(row["review_state"].is_null() && row["run_id"].is_null());
        assert_eq!(row["result"]["output"], "去开会");
        let occurrence = row["id"].as_str().unwrap();
        let completed = store.complete_reminder(occurrence).unwrap();
        assert!(completed["reminder_completed_at"].is_number());
        assert_eq!(store.complete_reminder(occurrence).unwrap(), completed);
        assert_eq!(store.board_task(occurrence).unwrap(), completed);
        assert!(store.board_pending().unwrap().is_empty());
    }
}

#[test]
fn board_exposes_schedule_rules_even_while_paused() {
    let store = Store::memory().unwrap();
    for rule in [
        json!({"every_ms": 90000}),
        json!({"calendar": {"time": "17:30", "timezone": "UTC", "weekdays": [1, 3, 5]}}),
    ] {
        let plan = store.board_transaction(|tx| change(tx, json!({
            "action": "create", "title": "归档", "instructions": "归档", "rule": rule
        }))).unwrap();
        let id = plan["id"].as_str().unwrap();
        assert_eq!(store.board_task(id).unwrap()["schedule_rule"], rule);
        store.board_transaction(|tx| change(tx, json!({"action": "pause", "id": id}))).unwrap();
        let paused = store.board_task(id).unwrap();
        assert_eq!(paused["schedule_rule"], rule);
        assert!(paused["notification_dates"].is_null());
    }
}
