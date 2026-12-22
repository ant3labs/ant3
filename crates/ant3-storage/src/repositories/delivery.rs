//! Storage-owned publication and delivery read models.
use crate::PResult;
use rusqlite::Transaction;
use rusqlite::params;

pub type ManifestRow = (String,String,i64,String,String,usize);

pub fn manifest_rows(tx: &Transaction<'_>, task: &str, limit: usize) -> PResult<Vec<ManifestRow>> {
    let mut statement = tx.prepare(
        "WITH RECURSIVE branch(id,run_id) AS (
            SELECT id,run_id FROM board_tasks WHERE id=?1
            UNION ALL SELECT b.id,b.run_id FROM board_tasks b JOIN branch p ON b.parent_id=p.id
            WHERE b.state='completed' AND b.created_at >= (SELECT created_at FROM board_tasks WHERE id=?1)
         ), sources(run_id,priority) AS (
            SELECT run_id,CASE WHEN id=?1 THEN 0 ELSE 1 END FROM branch
            UNION ALL SELECT r.id,2 FROM runs r JOIN branch b ON b.id=r.review_task_id
            WHERE r.review_decision='changes_requested' AND r.state='completed'
              AND r.created_at >= (SELECT created_at FROM board_tasks WHERE id=?1) AND r.id IS NOT b.run_id
            UNION ALL SELECT json_extract(e.body,'$.source_run_id'),2 FROM events e
            WHERE e.subject=?1 AND e.kind IN ('board.swarm_wait','board.coverage_retry')
              AND e.at >= (SELECT created_at FROM board_tasks WHERE id=?1)
              AND json_extract(e.body,'$.source_run_id') IS NOT (SELECT run_id FROM board_tasks WHERE id=?1)
         )
         SELECT a.id,a.name,a.bytes,a.digest,a.run_id,s.priority FROM sources s JOIN workspace_artifacts a ON a.run_id=s.run_id
         ORDER BY s.priority,a.created_at DESC,a.id LIMIT ?2",
    )?;
    statement.query_map(params![task, limit], |row| Ok((row.get(0)?,row.get(1)?,row.get(2)?,row.get(3)?,row.get(4)?,row.get(5)?)))?
        .collect::<Result<Vec<_>, _>>().map_err(Into::into)
}

pub type PriorPublicationRow = (String,String,String,String,Option<String>);

pub fn prior_publication_rows(tx: &Transaction<'_>, task: &str, before: i64) -> PResult<Vec<PriorPublicationRow>> {
    let mut statement = tx.prepare(
        "SELECT b.run_id,b.instance_id,a.id,a.name,a.path FROM events e JOIN board_members b ON b.run_id=json_extract(e.body,'$.run_id')
         JOIN runs r ON r.id=b.run_id JOIN workspace_artifacts a ON a.run_id=b.run_id
         WHERE e.subject=?1 AND e.kind='board.task_claimed' AND e.seq<?2 AND b.root_id=?1 AND b.claimed_task_id=?1
           AND r.state='completed' ORDER BY e.seq DESC,a.created_at DESC,a.rowid DESC LIMIT 15",
    )?;
    statement.query_map(params![task,before], |row| Ok((row.get(0)?,row.get(1)?,row.get(2)?,row.get(3)?,row.get(4)?)))?
        .collect::<Result<Vec<_>, _>>().map_err(Into::into)
}

pub struct BriefRow { pub id:String,pub title:String,pub answer:Option<String>,pub label:Option<String>,pub runtime:Option<String>,pub source:Option<String> }
pub fn brief_rows(tx: &Transaction<'_>, task: &str) -> PResult<Vec<BriefRow>> {
    let mut statement = tx.prepare(
        "SELECT id,substr(title,1,100),substr(json_extract(result,'$.output'),1,401),
                (SELECT label FROM board_evidence_sources WHERE task_id=board_tasks.id),json_extract(result,'$.runtime_sample'),json_extract(result,'$.source')
         FROM board_tasks WHERE parent_id=?1 AND state='completed'
         AND source_run_id=(SELECT source_run_id FROM board_tasks WHERE parent_id=?1 AND created_at >= (SELECT created_at FROM board_tasks WHERE id=?1)
             ORDER BY created_at DESC,rowid DESC LIMIT 1) ORDER BY created_at,id LIMIT 17",
    )?;
    statement.query_map([task], |row| Ok(BriefRow { id:row.get(0)?,title:row.get(1)?,answer:row.get(2)?,label:row.get(3)?,runtime:row.get(4)?,source:row.get(5)? }))?
        .collect::<Result<Vec<_>, _>>().map_err(Into::into)
}

pub fn remove_probe(tx: &Transaction<'_>, root: &str, run: &str) -> PResult<()> {
    tx.execute("DELETE FROM board_probes WHERE root_id=? AND offered_by=?", params![root,run])?;
    Ok(())
}

pub fn child_counts(tx: &Transaction<'_>, task: &str) -> PResult<(usize,usize)> {
    Ok(tx.query_row(
        "SELECT count(*) FILTER(WHERE (state!='completed' OR result IS NULL) AND error IS NOT 'goal_covered'),count(*) FROM board_tasks WHERE parent_id=?1 AND created_at >= (SELECT created_at FROM board_tasks WHERE id=?1)",
        [task], |row| Ok((row.get(0)?,row.get(1)?)))?)
}
