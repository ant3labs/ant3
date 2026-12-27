use chrono::{DateTime, Datelike, NaiveTime, TimeZone, Utc};
use chrono_tz::Tz;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub const MAX_SCHEDULES: usize = 100;
pub const MAX_INTERVAL_MS: i64 = 366 * 24 * 60 * 60 * 1000;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Calendar {
    time: String,
    timezone: String,
    weekdays: Vec<u32>,
}

impl Calendar {
    pub fn next(&self, after: i64) -> Result<i64, String> {
        let invalid = || "invalid_task_calendar".to_owned();
        let zone = self.timezone.parse::<Tz>().map_err(|_| invalid())?;
        let time = NaiveTime::parse_from_str(&self.time, "%H:%M").map_err(|_| invalid())?;
        if self.weekdays.is_empty()
            || self.weekdays.len() > 7
            || self.weekdays.iter().any(|day| !(1..=7).contains(day))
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
    pub fn from_message(text: &str) -> Result<Option<(Self, String)>, String> {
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
        let invalid = || "invalid_task_schedule".to_owned();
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
            return Ok(Some((
                Self::File(path.into()),
                instructions.trim().to_owned(),
            )));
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
            return Ok(Some((Self::At(time.into()), instructions.to_owned())));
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
            instructions.to_owned(),
        )))
    }

    pub fn timing(&self, at: i64) -> Result<(i64, Option<i64>, Option<String>), String> {
        let invalid = || "invalid_task_schedule".to_owned();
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
            Self::Calendar(calendar) => (
                calendar.next(at)?,
                None,
                Some(serde_json::to_string(calendar).map_err(|_| invalid())?),
            ),
            Self::File(_) => (at + 1000, Some(1000), None),
        };
        if due <= at || due - at > MAX_INTERVAL_MS {
            return Err(invalid());
        }
        Ok((due, interval, calendar))
    }
}

// Only watch existing regular files in explicitly registered folders. Never
// follow a replacement symlink or interpret an unavailable volume as a change.
pub fn version(path: &str) -> Option<String> {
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

pub fn rfc3339(milliseconds: i64) -> Option<String> {
    DateTime::<Utc>::from_timestamp_millis(milliseconds).map(|value| value.to_rfc3339())
}

pub fn next_due(
    calendar: Option<&str>,
    interval: Option<i64>,
    due_at: i64,
    at: i64,
) -> Result<Option<i64>, String> {
    match (calendar, interval) {
        (Some(rule), _) => {
            let calendar: Calendar =
                serde_json::from_str(rule).map_err(|_| "invalid_task_calendar".to_owned())?;
            Ok(Some(calendar.next(at)?))
        }
        (_, Some(interval)) if interval > 0 => Ok(Some(at - (at - due_at) % interval + interval)),
        (_, Some(_)) => Err("invalid_task_schedule".into()),
        _ => Ok(None),
    }
}

pub struct ScheduleSummary<'a> {
    pub id: &'a str,
    pub due_at: i64,
    pub interval_ms: Option<i64>,
    pub calendar: Option<&'a str>,
    pub paused: bool,
    pub file: Option<&'a str>,
    pub title: &'a str,
    pub last_task_id: Option<&'a str>,
    pub reminder: bool,
    pub instructions: Option<(&'a str, &'a str)>,
}

pub fn describe(summary: &ScheduleSummary<'_>) -> Value {
    let at = rfc3339(summary.due_at);
    let rule = if let Some(path) = summary.file {
        json!({"file": path})
    } else if let Some(rule) = summary.calendar {
        json!({"calendar": serde_json::from_str::<Value>(rule).unwrap_or_default()})
    } else if let Some(ms) = summary.interval_ms {
        json!({"every_ms": ms})
    } else {
        json!({"at": at})
    };
    let mut value = json!({
        "id": summary.id,
        "title": summary.title,
        "paused": summary.paused,
        "reminder": summary.reminder,
        "rule": rule,
        "next_at": if summary.paused || summary.file.is_some() { None } else { at },
        "last_task_id": summary.last_task_id,
    });
    if let Some((instructions, acceptance)) = summary.instructions {
        value["instructions"] = json!(instructions);
        value["acceptance"] = json!(acceptance);
    }
    value
}

pub fn list_response(items: Vec<Value>, now: i64, timezone: Option<&str>) -> Value {
    json!({
        "now": rfc3339(now),
        "timezone": timezone,
        "items": items,
    })
}

pub fn local_timezone() -> Option<String> {
    iana_time_zone::get_timezone().ok()
}
