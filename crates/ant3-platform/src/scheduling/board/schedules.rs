use super::*;

const MAX_SCHEDULES: usize = 100;
const MAX_INTERVAL_MS: i64 = 366 * 24 * 60 * 60 * 1000;

#[derive(Clone, Debug, serde::Serialize)]
pub enum Schedule {
    After(i64),
    Every(i64),
    At(String),
    File(String),
}

impl Schedule {
    pub fn from_message(text: &str) -> PResult<Option<(Self, &str)>> {
        let Some(message) = text.trim().strip_prefix("定时 ") else {
            return Ok(None);
        };
        let invalid = || fault(400, "invalid_task_schedule");
        if let Some(rest) = message.strip_prefix("文件变化 ") {
            let (path, instructions) = if let Some(quoted) = rest.trim().strip_prefix('"') {
                quoted.split_once('"').ok_or_else(invalid)?
            } else {
                rest.trim().split_once(char::is_whitespace).ok_or_else(invalid)?
            };
            if path.is_empty() || instructions.trim().is_empty() { return Err(invalid()); }
            return Ok(Some((Self::File(path.into()), instructions.trim())));
        }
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

// Only watch existing regular files in explicitly registered folders. Never
// follow a replacement symlink or interpret an unavailable volume as a change.
fn version(path: &str) -> Option<String> {
    let path=std::path::Path::new(path);
    if !path.is_absolute() || path.canonicalize().ok()? != path { return None; }
    let meta=path.symlink_metadata().ok()?;
    if !meta.is_file() {return None}
    let modified=meta.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?;
    Some(format!("{}:{}",meta.len(),modified.as_nanos()))
}

impl Store {
    pub fn schedule_board_task(&self, publication: &PublishInput, schedule: &Schedule, key: &str) -> PResult<Value> {
        publication.validate()?;
        key_valid(key)?;
        let fingerprint = serde_json::to_string(&(publication, schedule))?;
        let watch = if let Schedule::File(path) = schedule {
            let folder=self.colony_folders()?.into_iter().find(|f| std::path::Path::new(path).starts_with(&f.path))
                .ok_or_else(||fault(400,"watch_registered_file_required"))?;
            let stamp=version(path).ok_or_else(||fault(400,"watch_registered_file_required"))?;
            Some((folder.id,path,stamp))
        } else {None};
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
                Schedule::File(_) => (now+1000,Some(1000)),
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
            let task_id = new_id();
            insert_task(tx, &task_id, &task_id, None, publication, 0, None)?;
            tx.execute("UPDATE board_tasks SET state='scheduled' WHERE id=?", [&task_id])?;
            tx.execute(
                "INSERT INTO board_schedules(task_id,due_at,interval_ms,publication) VALUES(?,?,?,?)",
                params![task_id, due_at, interval, serde_json::to_string(publication)?],
            )?;
            if let Some((folder,path,stamp))=&watch {
                tx.execute("INSERT INTO board_file_watches(task_id,folder_id,path,version) VALUES(?,?,?,?)",
                    params![task_id,folder,path,stamp])?;
            }
            conversation::freeze(tx, &task_id, &publication.instructions)?;
            event(tx, "board.task_scheduled", &task_id, json!({"due_at":due_at,"interval_ms":interval}))?;
            receipt(tx, "schedule", key, &fingerprint, json!({"id":task_id}))?;
            task(tx, &task_id)
        })
    }

    pub fn release_due_board_tasks(&self, at: i64) -> PResult<usize> {
        let samples = {
            let connection=self.lock()?;
            let mut stmt=connection.prepare(
                "SELECT w.task_id,w.path FROM board_file_watches w
                 JOIN board_schedules s ON s.task_id=w.task_id
                 JOIN colony_environment_folders f ON f.id=w.folder_id
                 WHERE w.checked_at<=? AND s.due_at<=? ORDER BY w.checked_at LIMIT 16")?;
            stmt.query_map(params![at-1000,at], |r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?)))?
                .collect::<Result<Vec<_>,_>>()?
        };
        let versions: Vec<_>=samples.into_iter().map(|(id,path)|(id,version(&path))).collect();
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
                "SELECT s.task_id,s.due_at,s.interval_ms,s.publication FROM board_schedules s
                 LEFT JOIN board_tasks last ON last.id=s.last_task_id
                 LEFT JOIN board_file_watches w ON w.task_id=s.task_id
                 LEFT JOIN colony_environment_folders f ON f.id=w.folder_id
                 WHERE s.due_at<=? AND (w.task_id IS NULL OR
                    (w.checked_at=?1 AND w.changed_at<=?1-1000 AND f.id IS NOT NULL))
                   AND (last.id IS NULL OR last.state NOT IN ('pending','running','waiting'))
                 ORDER BY s.due_at,s.task_id LIMIT ?",
            )?;
            let rows = statement.query_map(params![at, room.min(8)], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?, row.get::<_, Option<i64>>(2)?, row.get::<_, String>(3)?))
            })?.collect::<Result<Vec<_>, _>>()?;
            drop(statement);
            for (schedule_id, due_at, interval, publication) in &rows {
                let fired = if let Some(interval) = interval {
                    let publication: PublishInput = serde_json::from_str(publication)?;
                    let task_id = new_id();
                    insert_task(tx, &task_id, &task_id, None, &publication, 0, None)?;
                    conversation::freeze(tx, &task_id, &publication.instructions)?;
                    tx.execute("UPDATE board_file_watches SET version=candidate,candidate=NULL,changed_at=NULL
                        WHERE task_id=? AND candidate IS NOT NULL",[schedule_id])?;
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

#[test]
fn watch_is_scoped_and_coalesces_edits() {
    let store=Store::memory().unwrap();
    let root=std::env::temp_dir().canonicalize().unwrap().join(new_id());
    std::fs::create_dir(&root).unwrap();
    let file=root.join("sample file");
    std::fs::write(&file,"a").unwrap();
    let input=PublishInput {title:"watch".into(),instructions:"check".into(),acceptance:"ok".into(),verification:None,energy_budget:None};
    let text=format!("定时 文件变化 \"{}\" check",file.display());
    let (schedule,_) = Schedule::from_message(&text).unwrap().unwrap();
    assert!(store.schedule_board_task(&input,&schedule,"watch").is_err());
    store.register_colony_folders(vec![root.display().to_string()]).unwrap();
    let task=store.schedule_board_task(&input,&schedule,"watch").unwrap();
    let due=task["scheduled_at"].as_i64().unwrap();
    assert_eq!(store.release_due_board_tasks(due).unwrap(),0);
    std::fs::write(&file,"ab").unwrap();
    assert_eq!(store.release_due_board_tasks(due+1000).unwrap(),0);
    std::fs::write(&file,"abc").unwrap();
    assert_eq!(store.release_due_board_tasks(due+2000).unwrap(),0);
    assert_eq!(store.release_due_board_tasks(due+3000).unwrap(),1);
    assert_eq!(store.release_due_board_tasks(due+4000).unwrap(),0);
    store.cancel_board_task(task["id"].as_str().unwrap()).unwrap();
    std::fs::remove_dir_all(root).unwrap();
}
