//! The publication index is shared by workers, the delivery view and frozen audits.
use super::*;

pub(crate) const MAX_FILES: usize = 64;

/// A continuation reuses the root ID but advances created_at. A revision keeps
/// created_at, and its previous result lives on the reviewed run.
pub(crate) fn manifest(tx: &Transaction<'_>, task: &str) -> PResult<(Vec<Value>, bool)> {
    let mut stmt = tx.prepare(
        "WITH RECURSIVE branch(id,run_id) AS (
            SELECT id,run_id FROM board_tasks WHERE id=?1
            UNION ALL
            SELECT b.id,b.run_id FROM board_tasks b JOIN branch p ON b.parent_id=p.id
            WHERE b.state='completed' AND b.created_at >= (SELECT created_at FROM board_tasks WHERE id=?1)
         ), sources(run_id,priority) AS (
            SELECT run_id,CASE WHEN id=?1 THEN 0 ELSE 1 END FROM branch
            UNION ALL
            SELECT r.id,2 FROM runs r JOIN branch b ON b.id=r.review_task_id
            WHERE r.review_decision='changes_requested' AND r.state='completed'
              AND r.created_at >= (SELECT created_at FROM board_tasks WHERE id=?1)
              AND r.id IS NOT b.run_id
            UNION ALL
            SELECT json_extract(e.body,'$.source_run_id'),2 FROM events e
            WHERE e.subject=?1 AND e.kind IN ('board.swarm_wait','board.coverage_retry')
              AND e.at >= (SELECT created_at FROM board_tasks WHERE id=?1)
              AND json_extract(e.body,'$.source_run_id') IS NOT (SELECT run_id FROM board_tasks WHERE id=?1)
         )
         SELECT a.id,a.name,a.bytes,a.digest,a.run_id,s.priority
         FROM sources s JOIN workspace_artifacts a ON a.run_id=s.run_id
         ORDER BY s.priority,a.created_at DESC,a.id LIMIT ?2",
    )?;
    let mut files = stmt
        .query_map(params![task, MAX_FILES + 1], |row| {
            let priority: usize = row.get(5)?;
            let id: String = row.get(0)?;
            Ok(
                json!({"id":id,"name":row.get::<_,String>(1)?,"bytes":row.get::<_,i64>(2)?,
            "digest":row.get::<_,String>(3)?,"source_run_id":row.get::<_,String>(4)?,
            "role":(["current","contribution","previous"][priority]),
            "url":format!("ant3-artifact:{id}")}),
            )
        })?
        .collect::<Result<Vec<_>, _>>()?;
    let truncated = files.len() > MAX_FILES;
    files.truncate(MAX_FILES);
    Ok((files, truncated))
}

/// Give the worker stable handles, never the contents of an entire task tree.
pub(super) fn index(tx: &Transaction<'_>, task: &str) -> PResult<Value> {
    let (files, mut truncated) = manifest(tx, task)?;
    let mut entries = vec![];
    let mut remaining = 6144;
    for file in files {
        let item = json!({"id":file["id"],"name":file["name"],"role":file["role"]});
        let bytes = item.to_string().len() + 1;
        if bytes > remaining {
            truncated = true;
            break;
        }
        remaining -= bytes;
        entries.push(item);
    }
    Ok(json!({"files":entries,"truncated":truncated}))
}

/// Keep the initial handoff small. The newest split owns the current delta.
/// Older results stay addressable without copying their reports into each run.
pub(super) fn brief(tx: &Transaction<'_>, task: &str) -> PResult<Value> {
    let mut stmt = tx.prepare(
        "SELECT id,substr(title,1,100),substr(json_extract(result,'$.output'),1,401)
         FROM board_tasks WHERE parent_id=?1 AND state='completed'
         AND source_run_id=(SELECT source_run_id FROM board_tasks
             WHERE parent_id=?1 AND created_at >= (SELECT created_at FROM board_tasks WHERE id=?1)
             ORDER BY created_at DESC,rowid DESC LIMIT 1)
         ORDER BY created_at,id LIMIT 17",
    )?;
    let mut children = Vec::new();
    let mut remaining = 8192;
    let mut truncated = false;
    for row in stmt.query_map([task], |r| {
        let answer: Option<String> = r.get(2)?;
        let full = answer.as_ref().is_some_and(|s| s.chars().count() <= 400);
        Ok(
            json!({"task_id":r.get::<_,String>(0)?,"title":r.get::<_,String>(1)?,
            "complete_answer":full,"answer":answer.unwrap_or_default()}),
        )
    })? {
        let child = row?;
        let size = child.to_string().len() + 1;
        if size > remaining || children.len() == 16 {
            truncated = true;
            break;
        }
        remaining -= size;
        children.push(child);
    }
    Ok(json!({"latest_children":children,"more_children":truncated,"publications":index(tx,task)?}))
}

pub(super) fn preflight(store: &Store, run: &str, mut receipt: Value) -> PResult<Value> {
    store.transaction(|tx| {
        let scope = active_scope(tx,run)?;
        let id = scope["claimed_task_id"].as_str().ok_or_else(||fault(409,"board_claim_required"))?;
        // Do not let an unclaimed suggestion race final delivery.
        tx.execute("DELETE FROM board_probes WHERE root_id=? AND offered_by=?", params![id, run])?;
        let (missing, total): (usize,usize) = tx.query_row(
            "SELECT count(*) FILTER(WHERE (state!='completed' OR result IS NULL) AND error IS NOT 'goal_covered'), count(*)
             FROM board_tasks WHERE parent_id=?1 AND created_at >= (SELECT created_at FROM board_tasks WHERE id=?1)",
            [id],|r|Ok((r.get(0)?,r.get(1)?)))?;
        let files = index(tx,id)?;
        receipt["preflight"] = json!({"children":total,"unresolved_children":missing,
            "untrusted_publications":files});
        let ledger = coverage::current(tx,id)?;
        if !ledger["areas"].as_array().unwrap().is_empty() {
            receipt["preflight"]["coverage"] = coverage::compact(&ledger);
            if !ledger["unresolved"].as_array().unwrap().is_empty() {
                receipt.as_object_mut().unwrap().remove("kind");
                receipt["next_action"]=json!("Assess unresolved areas before delivery. If waiting on active peers, yield a checkpoint.");
            }
        }
        Ok(receipt)
    })
}
