//! Storage-owned workshop board projections and state transitions.
use crate::PResult;
use rusqlite::{OptionalExtension, Transaction, params};

pub fn cycle(tx: &Transaction<'_>, root: &str) -> PResult<i64> {
    Ok(tx.query_row(
        "SELECT coalesce(max(seq),0) FROM events WHERE subject=? AND kind IN ('board.task_reviewed','task.input_received') AND ((kind='board.task_reviewed' AND json_extract(body,'$.decision')='changes_requested') OR (kind='task.input_received' AND json_extract(body,'$.mode')='continuation'))",
        [root], |row| row.get(0))?)
}

pub fn change_counts(tx: &Transaction<'_>, root: &str, start: i64) -> PResult<(usize,usize)> {
    Ok(tx.query_row("SELECT count(*) FILTER(WHERE json_extract(body,'$.change')='note'),count(*) FILTER(WHERE json_extract(body,'$.change')='artifact') FROM events WHERE subject=? AND kind='board.workshop' AND seq>?", params![root,start], |row| Ok((row.get(0)?,row.get(1)?)))?)
}

pub fn relay_progress(tx: &Transaction<'_>, message: &str, task: &str, at: i64, before: i64) -> PResult<Option<String>> {
    Ok(tx.query_row("UPDATE board_tasks SET progress_message=?1,progress_run_id=run_id,progress_updated_at=?2 WHERE id=?3 AND state IN ('running','waiting') AND run_id IS NOT NULL AND progress_message IS NOT ?1 AND coalesce(progress_updated_at,0)<=?4 RETURNING run_id", params![message,at,task,before], |row| row.get(0)).optional()?)
}

pub fn publication_root(tx: &Transaction<'_>, run: &str) -> PResult<Option<String>> {
    Ok(tx.query_row("SELECT root_id FROM board_members WHERE run_id=? AND claimed_task_id=root_id", [run], |row| row.get(0)).optional()?)
}

pub fn stale_publication(tx: &Transaction<'_>, root: &str, start: i64, run: &str) -> PResult<bool> {
    Ok(tx.query_row("SELECT EXISTS(SELECT 1 FROM events e JOIN board_coverage c ON c.root_id=e.subject AND c.cycle=?2 AND c.gap_key=json_extract(e.body,'$.data.key') WHERE e.subject=?1 AND e.kind='board.workshop' AND c.status='open' AND json_extract(e.body,'$.change')='reopened' AND e.seq>(SELECT max(seq) FROM events WHERE subject=?1 AND seq>?2 AND kind='board.workshop' AND json_extract(body,'$.change')='converging' AND json_extract(body,'$.source_run_id')=?3))", params![root,start,run], |row| row.get(0))?)
}

pub fn closing(tx: &Transaction<'_>, root: &str, start: i64) -> PResult<bool> {
    Ok(tx.query_row("SELECT coalesce((SELECT json_extract(body,'$.change')='converging' FROM events WHERE subject=? AND seq>? AND kind='board.workshop' AND json_extract(body,'$.change') IN ('converging','reopened') ORDER BY seq DESC LIMIT 1),0)", params![root,start], |row| row.get(0))?)
}

pub fn opportunities_active(tx: &Transaction<'_>, root: &str, cycle: i64) -> PResult<bool> {
    Ok(tx.query_row("SELECT EXISTS(SELECT 1 FROM board_opportunities WHERE root_id=? AND cycle=?)", params![root,cycle], |row| row.get(0))?)
}

pub type GapRow = (String,String,String,String,Option<String>,Option<String>);
pub fn gaps(tx: &Transaction<'_>, root: &str, cycle: i64) -> PResult<Vec<GapRow>> {
    let mut statement=tx.prepare("SELECT o.task_id,o.gap_key,substr(b.title,1,80),b.state,b.error,b.run_id FROM board_opportunities o JOIN board_tasks b ON b.id=o.task_id WHERE o.root_id=? AND o.cycle=? ORDER BY b.created_at,b.rowid")?;
    statement.query_map(params![root,cycle], |row| Ok((row.get(0)?,row.get(1)?,row.get(2)?,row.get(3)?,row.get(4)?,row.get(5)?)))?.collect::<Result<Vec<_>,_>>().map_err(Into::into)
}

pub fn root_details(tx: &Transaction<'_>, root: &str, cycle: i64) -> PResult<(String,String,bool,bool)> {
    Ok(tx.query_row("SELECT substr(instructions,1,1200),substr(acceptance,1,600),collaboration,EXISTS(SELECT 1 FROM events WHERE subject=?1 AND kind='board.task_split' AND seq>?2) FROM board_tasks WHERE id=?1", params![root,cycle], |row| Ok((row.get(0)?,row.get(1)?,row.get(2)?,row.get(3)?)))?)
}

pub fn delete_assist(tx: &Transaction<'_>, root: &str, cycle: i64, gap: &str) -> PResult<()> { tx.execute("DELETE FROM board_assists WHERE root_id=? AND cycle=? AND gap_key=?", params![root,cycle,gap])?; Ok(()) }
pub fn insert_opportunity(tx: &Transaction<'_>, task: &str, root: &str, cycle: i64, gap: &str, run: &str) -> PResult<()> { tx.execute("INSERT INTO board_opportunities(task_id,root_id,cycle,gap_key,opened_by) VALUES(?,?,?,?,?)", params![task,root,cycle,gap,run])?; Ok(()) }
pub fn task_owned(tx: &Transaction<'_>, task: &str, run: &str) -> PResult<bool> { Ok(tx.query_row("SELECT EXISTS(SELECT 1 FROM board_tasks b JOIN board_tasks g ON g.id=b.root_id WHERE b.id=? AND b.state='running' AND b.run_id=? AND g.collaboration=1)", params![task,run], |row| row.get(0))?) }
pub fn mark_portable(tx: &Transaction<'_>, task: &str) -> PResult<()> { tx.execute("INSERT INTO board_portable_tasks(task_id) VALUES(?)", [task])?; Ok(()) }
pub fn pending_unassigned(tx: &Transaction<'_>, task: &str) -> PResult<bool> { Ok(tx.query_row("SELECT state='pending' AND route_state='unassigned' FROM board_tasks WHERE id=?", [task], |row| row.get(0))?) }
pub fn member_root(tx: &Transaction<'_>, run: &str) -> PResult<Option<String>> { Ok(tx.query_row("SELECT m.root_id FROM board_members m JOIN board_tasks g ON g.id=m.root_id WHERE m.run_id=? AND m.claimed_task_id IS NOT NULL AND g.collaboration=1", [run], |row| row.get(0)).optional()?) }
pub fn workshop_events(tx: &Transaction<'_>, root: &str, start: i64, run: &str) -> PResult<Vec<(i64,String)>> { let mut s=tx.prepare("SELECT seq,body FROM events WHERE subject=?1 AND kind='board.workshop' AND seq>?2 AND json_extract(body,'$.source_run_id')!=?3 ORDER BY seq DESC LIMIT 9")?; s.query_map(params![root,start,run], |row| Ok((row.get(0)?,row.get(1)?)))?.collect::<Result<Vec<_>,_>>().map_err(Into::into) }
pub fn swarm_wait(tx: &Transaction<'_>, root: &str) -> PResult<(i64,usize)> { Ok(tx.query_row("SELECT seq,json_extract(body,'$.settled') FROM events WHERE subject=? AND kind='board.swarm_wait' ORDER BY seq DESC LIMIT 1", [root], |row| Ok((row.get(0)?,row.get(1)?)))?) }
pub fn workshop_changed(tx: &Transaction<'_>, root: &str, seq: i64) -> PResult<bool> { Ok(tx.query_row("SELECT EXISTS(SELECT 1 FROM events WHERE subject=? AND seq>? AND kind='board.workshop' AND json_extract(body,'$.change') IN ('note','artifact','conflict','reopened','offered'))", params![root,seq], |row| row.get(0))?) }

pub struct WorkshopChangeData {
    pub root: String,
    pub cycle: i64,
    pub changes: Vec<String>,
    pub truncated: bool,
    pub coverage: Vec<(String, String, String, String)>,
    pub gaps: Vec<GapRow>,
    pub assists: Vec<(String, String, Option<String>)>,
}

impl crate::Database {
    pub fn workshop_change_data(
        &self,
        run: &str,
        after: i64,
    ) -> PResult<Option<WorkshopChangeData>> {
        self.transaction(|tx| {
            let Some(root) = member_root(tx, run)? else {
                return Ok(None);
            };
            let cycle = cycle(tx, &root)?;
            let rows = workshop_events(tx, &root, after.max(cycle), run)?;
            let mut cursor = after;
            let mut changes = Vec::new();
            let mut remaining = 4096;
            let mut truncated = false;
            for (seq, body) in rows {
                cursor = cursor.max(seq);
                if changes.len() == 8 || body.len() > remaining {
                    truncated = true;
                    break;
                }
                remaining -= body.len();
                changes.push(body);
            }
            if cursor == after {
                return Ok(None);
            }
            changes.reverse();
            let coverage = crate::repositories::coverage::view_rows(tx, &root, cycle)?;
            let gaps = gaps(tx, &root, cycle)?;
            let assists = crate::repositories::coverage::assist_rows(tx, &root, cycle)?;
            Ok(Some(WorkshopChangeData {
                root,
                cycle,
                changes,
                truncated,
                coverage,
                gaps,
                assists,
            }))
        })
    }
}
