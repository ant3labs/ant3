//! Storage-owned schedule tables and projections.
use crate::PResult;
use rusqlite::{OptionalExtension, Transaction, params};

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
    for row in statement.query_map([], |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)))? {
        let (id, folder) = row?;
        if std::path::Path::new(path).starts_with(folder) {
            return Ok(Some(id));
        }
    }
    Ok(None)
}

pub fn insert_file_watch(tx: &Transaction<'_>, task: &str, folder: &str, path: &str, version: &str) -> PResult<()> {
    tx.execute(
        "INSERT INTO board_file_watches(task_id,folder_id,path,version) VALUES(?,?,?,?)",
        params![task, folder, path, version],
    )?;
    Ok(())
}

pub fn schedule_count(tx: &Transaction<'_>) -> PResult<usize> {
    Ok(tx.query_row("SELECT count(*) FROM board_schedules", [], |row| row.get(0))?)
}

pub fn mark_scheduled(tx: &Transaction<'_>, task: &str) -> PResult<()> {
    tx.execute("UPDATE board_tasks SET state='scheduled' WHERE id=?", [task])?;
    Ok(())
}

pub fn schedule_timing(tx: &Transaction<'_>, task: &str) -> PResult<(i64, Option<i64>)> {
    Ok(tx.query_row(
        "SELECT due_at,interval_ms FROM board_schedules WHERE task_id=?",
        [task], |row| Ok((row.get(0)?, row.get(1)?)),
    )?)
}

pub fn schedule_publication(tx: &Transaction<'_>, task: &str) -> PResult<String> {
    Ok(tx.query_row("SELECT publication FROM board_schedules WHERE task_id=?", [task], |row| row.get(0))?)
}

pub fn set_schedule_publication(tx: &Transaction<'_>, task: &str, publication: &str) -> PResult<()> {
    tx.execute("UPDATE board_schedules SET publication=? WHERE task_id=?", params![publication, task])?;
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
    Ok(tx.query_row("SELECT due_at FROM board_schedules WHERE task_id=?", [task], |row| row.get(0))?)
}

pub fn set_schedule_due(tx: &Transaction<'_>, task: &str, due: i64) -> PResult<()> {
    tx.execute("UPDATE board_schedules SET due_at=? WHERE task_id=?", params![due, task])?;
    Ok(())
}

pub type ScheduleRecord = (i64, Option<i64>, Option<String>, bool, Option<String>, String, Option<String>, bool);

pub fn schedule_record(tx: &Transaction<'_>, task: &str) -> PResult<Option<ScheduleRecord>> {
    Ok(tx.query_row(
        "SELECT s.due_at,s.interval_ms,o.calendar,coalesce(o.paused,0),w.path,t.title,s.last_task_id,coalesce(o.reminder,0)
         FROM board_schedules s JOIN board_tasks t ON t.id=s.task_id
         LEFT JOIN board_schedule_options o ON o.task_id=s.task_id
         LEFT JOIN board_file_watches w ON w.task_id=s.task_id WHERE s.task_id=?",
        [task], |row| Ok((row.get(0)?,row.get(1)?,row.get(2)?,row.get(3)?,row.get(4)?,row.get(5)?,row.get(6)?,row.get(7)?)),
    ).optional()?)
}

pub fn scheduled_ids(tx: &Transaction<'_>) -> PResult<Vec<String>> {
    let mut statement = tx.prepare("SELECT task_id FROM board_schedules ORDER BY due_at,task_id")?;
    statement.query_map([], |row| row.get(0))?
        .collect::<Result<Vec<_>, _>>().map_err(Into::into)
}
