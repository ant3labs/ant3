use super::*;

const MAX_SCHEDULES: usize = 100;
const MAX_INTERVAL_MS: i64 = 366 * 24 * 60 * 60 * 1000;

#[derive(Clone, Debug, serde::Serialize)]
pub enum Schedule {
    After(i64),
    Every(i64),
    At(String),
}

impl Schedule {
    pub fn from_message(text: &str) -> PResult<Option<(Self, &str)>> {
        let Some(message) = text.trim().strip_prefix("定时 ") else {
            return Ok(None);
        };
        let invalid = || fault(400, "invalid_task_schedule");
        let (time, instructions) = message.trim().split_once(char::is_whitespace).ok_or_else(invalid)?;
        let instructions = instructions.trim();
        if instructions.is_empty() {
            return Err(invalid());
        }
        if time.contains('T') && (time.ends_with('Z') || time.get(10..).is_some_and(|suffix| suffix.contains(['+', '-']))) {
            return Ok(Some((Self::At(time.into()), instructions)));
        }
        let (repeat, duration) = if let Some(duration) = time.strip_prefix('每') {
            (true, duration)
        } else {
            (false, time.strip_suffix('后').ok_or_else(invalid)?)
        };
        let (value, factor) = [("秒", 1000), ("分钟", 60_000), ("小时", 3_600_000), ("天", 86_400_000)]
            .into_iter()
            .find_map(|(unit, factor)| duration.strip_suffix(unit).map(|value| (value, factor)))
            .ok_or_else(invalid)?;
        let milliseconds = value.parse::<i64>().ok().and_then(|value| value.checked_mul(factor))
            .filter(|value| (1..=MAX_INTERVAL_MS).contains(value)).ok_or_else(invalid)?;
        Ok(Some((if repeat { Self::Every(milliseconds) } else { Self::After(milliseconds) }, instructions)))
    }
}

impl Store {
    pub fn schedule_board_task(&self, publication: &PublishInput, schedule: &Schedule, key: &str) -> PResult<Value> {
        publication.validate()?;
        key_valid(key)?;
        let fingerprint = serde_json::to_string(&(publication, schedule))?;
        self.board_transaction(|tx| {
            if let Some(prior) = replay(tx, "schedule", key, &fingerprint)? {
                return task(tx, prior["id"].as_str().ok_or_else(|| fault(500, "invalid_schedule_receipt"))?);
            }
            let count: usize = tx.query_row("SELECT count(*) FROM board_schedules", [], |row| row.get(0))?;
            if count >= MAX_SCHEDULES {
                return Err(fault(409, "board_schedule_limit"));
            }
            let now = now();
            let (due_at, interval) = match schedule {
                Schedule::After(delay) => (now + delay, None),
                Schedule::Every(interval) => (now + interval, Some(*interval)),
                Schedule::At(time) => {
                    let timestamp: Option<i64> = tx.query_row("SELECT unixepoch(?) * 1000", [time], |row| row.get(0))?;
                    (timestamp.ok_or_else(|| fault(400, "invalid_task_schedule"))?, None)
                }
            };
            if due_at <= now || due_at - now > MAX_INTERVAL_MS {
                return Err(fault(400, "invalid_task_schedule"));
            }
            let task_id = new_task_id();
            insert_task(tx, &task_id, &task_id, None, publication, 0, None)?;
            tx.execute("UPDATE board_tasks SET state='scheduled' WHERE id=?", [&task_id])?;
            tx.execute(
                "INSERT INTO board_schedules(task_id,due_at,interval_ms,publication) VALUES(?,?,?,?)",
                params![task_id, due_at, interval, serde_json::to_string(publication)?],
            )?;
            conversation::freeze(tx, &task_id, &publication.instructions)?;
            event(tx, "board.task_scheduled", &task_id, json!({"due_at":due_at,"interval_ms":interval}))?;
            receipt(tx, "schedule", key, &fingerprint, json!({"id":task_id}))?;
            task(tx, &task_id)
        })
    }

    pub fn release_due_board_tasks(&self, at: i64) -> PResult<usize> {
        self.board_transaction(|tx| {
            let room = crate::limits::BOARD_ACTIVE_ROOTS.saturating_sub(active_root_count(tx)?);
            if room == 0 {
                return Ok(0);
            }
            let mut statement = tx.prepare(
                "SELECT s.task_id,s.due_at,s.interval_ms,s.publication FROM board_schedules s
                 LEFT JOIN board_tasks last ON last.id=s.last_task_id
                 WHERE s.due_at<=? AND (last.id IS NULL OR last.state NOT IN ('pending','running','waiting'))
                 ORDER BY s.due_at,s.task_id LIMIT ?",
            )?;
            let rows = statement.query_map(params![at, room.min(8)], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?, row.get::<_, Option<i64>>(2)?, row.get::<_, String>(3)?))
            })?.collect::<Result<Vec<_>, _>>()?;
            drop(statement);
            for (schedule_id, due_at, interval, publication) in &rows {
                let fired = if let Some(interval) = interval {
                    let publication: PublishInput = serde_json::from_str(publication)?;
                    let task_id = new_task_id();
                    insert_task(tx, &task_id, &task_id, None, &publication, 0, None)?;
                    conversation::freeze(tx, &task_id, &publication.instructions)?;
                    let next_due = at - (at - due_at) % interval + interval;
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
                event(tx, "board.schedule_fired", &fired, json!({"schedule_id":schedule_id,"due_at":due_at}))?;
            }
            Ok(rows.len())
        })
    }
}
