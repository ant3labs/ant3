//! Storage-owned publication and delivery read models.
use crate::PResult;
use rusqlite::Transaction;
use rusqlite::params;

pub type ManifestRow = (String, String, i64, String, String, usize);

pub struct DeliveryPreflight {
    pub task: String,
    pub missing_children: usize,
    pub total_children: usize,
    pub manifest: Vec<ManifestRow>,
    pub coverage: Vec<(String, String, String, String)>,
}

pub fn manifest_rows(tx: &Transaction<'_>, task: &str, limit: usize) -> PResult<Vec<ManifestRow>> {
    let mut statement = tx.prepare(
        "WITH RECURSIVE branch(id,run_id) AS (
            SELECT id,run_id FROM board_tasks WHERE id=?1
            UNION ALL SELECT b.id,b.run_id FROM board_tasks b JOIN branch p ON b.parent_id=p.id
            WHERE b.state='completed' AND b.created_at >= (SELECT created_at FROM board_tasks WHERE id=?1)
         ), sources(run_id,priority) AS (
            SELECT run_id,CASE WHEN id=?1 THEN 0 ELSE 1 END FROM branch WHERE run_id IS NOT NULL
            UNION ALL SELECT r.id,2 FROM runs r JOIN branch b ON b.id=r.review_task_id
            WHERE r.review_decision='changes_requested' AND r.state='completed'
              AND r.created_at >= (SELECT created_at FROM board_tasks WHERE id=?1) AND r.id IS NOT b.run_id
            UNION ALL SELECT json_extract(e.body,'$.source_run_id'),2 FROM events e
            WHERE e.subject=?1 AND e.kind IN ('board.swarm_wait','board.coverage_retry')
              AND e.at >= (SELECT created_at FROM board_tasks WHERE id=?1)
              AND json_extract(e.body,'$.source_run_id') IS NOT (SELECT run_id FROM board_tasks WHERE id=?1)
            UNION ALL SELECT bm.run_id,2 FROM board_members bm JOIN runs r ON r.id=bm.run_id
            WHERE bm.root_id=?1 AND r.state IN ('completed','cancelled','interrupted','failed')
              AND (SELECT parent_id FROM board_tasks WHERE id=?1) IS NULL
         ), ranked(run_id,priority) AS (
            SELECT run_id,MIN(priority) FROM sources WHERE run_id IS NOT NULL GROUP BY run_id
         )
         SELECT a.id,a.name,a.bytes,a.digest,a.run_id,r.priority FROM ranked r JOIN workspace_artifacts a ON a.run_id=r.run_id
         ORDER BY r.priority,a.created_at DESC,a.id LIMIT ?2",
    )?;
    statement
        .query_map(params![task, limit], |row| {
            Ok((
                row.get(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
                row.get(5)?,
            ))
        })?
        .collect::<Result<Vec<_>, _>>()
        .map_err(Into::into)
}

pub type PriorPublicationRow = (String, String, String, String, Option<String>);

pub fn prior_publication_rows(
    tx: &Transaction<'_>,
    task: &str,
    before: i64,
) -> PResult<Vec<PriorPublicationRow>> {
    let mut statement = tx.prepare(
        "SELECT b.run_id,b.instance_id,a.id,a.name,a.path FROM events e JOIN board_members b ON b.run_id=json_extract(e.body,'$.run_id')
         JOIN runs r ON r.id=b.run_id JOIN workspace_artifacts a ON a.run_id=b.run_id
         WHERE e.subject=?1 AND e.kind='board.task_claimed' AND e.seq<?2 AND b.root_id=?1 AND b.claimed_task_id=?1
           AND r.state='completed' ORDER BY e.seq DESC,a.created_at DESC,a.rowid DESC LIMIT 15",
    )?;
    statement
        .query_map(params![task, before], |row| {
            Ok((
                row.get(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
            ))
        })?
        .collect::<Result<Vec<_>, _>>()
        .map_err(Into::into)
}

pub struct BriefRow {
    pub id: String,
    pub title: String,
    pub state: String,
    pub error: Option<String>,
    pub required: bool,
    pub answer: Option<String>,
    pub label: Option<String>,
    pub runtime: Option<String>,
    pub source: Option<String>,
}
pub fn brief_rows(tx: &Transaction<'_>, task: &str) -> PResult<Vec<BriefRow>> {
    let mut statement = tx.prepare(
        "SELECT id,substr(title,1,100),state,error,required_for_parent,
                CASE WHEN state='completed' THEN substr(json_extract(result,'$.output'),1,401) END,
                (SELECT label FROM board_evidence_sources WHERE task_id=board_tasks.id),json_extract(result,'$.runtime_sample'),json_extract(result,'$.source')
         FROM board_tasks WHERE parent_id=?1 AND state IN ('completed','failed','blocked','cancelled')
         AND source_run_id=(SELECT source_run_id FROM board_tasks WHERE parent_id=?1 AND source_run_id IS NOT NULL
             AND created_at >= (SELECT created_at FROM board_tasks WHERE id=?1)
             ORDER BY created_at DESC,rowid DESC LIMIT 1) ORDER BY created_at,id LIMIT 17",
    )?;
    statement
        .query_map([task], |row| {
            Ok(BriefRow {
                id: row.get(0)?,
                title: row.get(1)?,
                state: row.get(2)?,
                error: row.get(3)?,
                required: row.get(4)?,
                answer: row.get(5)?,
                label: row.get(6)?,
                runtime: row.get(7)?,
                source: row.get(8)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()
        .map_err(Into::into)
}

pub fn remove_probe(tx: &Transaction<'_>, root: &str, run: &str) -> PResult<()> {
    tx.execute(
        "DELETE FROM board_probes WHERE root_id=? AND offered_by=?",
        params![root, run],
    )?;
    Ok(())
}

pub fn child_counts(tx: &Transaction<'_>, task: &str) -> PResult<(usize, usize)> {
    Ok(tx.query_row(
        "SELECT count(*) FILTER(WHERE (state!='completed' OR result IS NULL) AND error IS NOT 'goal_covered'),count(*) FROM board_tasks WHERE parent_id=?1 AND created_at >= (SELECT created_at FROM board_tasks WHERE id=?1)",
        [task], |row| Ok((row.get(0)?,row.get(1)?)))?)
}

impl crate::Database {
    pub fn prior_publication_rows(
        &self,
        task: &str,
        before: i64,
    ) -> PResult<Vec<PriorPublicationRow>> {
        self.read_transaction(|tx| prior_publication_rows(tx, task, before))
    }

    pub fn brief_rows(&self, task: &str) -> PResult<Vec<BriefRow>> {
        self.read_transaction(|tx| brief_rows(tx, task))
    }

    pub fn manifest_rows(&self, task: &str, limit: usize) -> PResult<Vec<ManifestRow>> {
        self.read_transaction(|tx| manifest_rows(tx, task, limit))
    }
}

impl crate::Database {
    /// Remove stale probes and take the delivery inputs from one write snapshot.
    /// The caller only formats the returned rows and applies product policy.
    pub fn delivery_preflight(&self, run: &str) -> PResult<DeliveryPreflight> {
        self.immediate_transaction(|tx| {
            let scope = crate::repositories::board::scope(tx, run)?
                .ok_or_else(|| crate::fault(403, "board_run_not_authorized"))?;
            if scope.state != "running" || scope.cancelled {
                return Err(crate::fault(403, "board_run_not_active"));
            }
            let root_state = crate::repositories::board::task_base(tx, &scope.root)?
                .and_then(|task| task["state"].as_str().map(str::to_owned))
                .ok_or_else(|| crate::fault(404, "board_task_not_found"))?;
            if ["failed", "blocked", "cancelled", "completed"].contains(&root_state.as_str()) {
                return Err(crate::fault(403, "board_root_not_active"));
            }
            let task = scope
                .claimed
                .ok_or_else(|| crate::fault(409, "board_claim_required"))?;
            remove_probe(tx, &task, run)?;
            let (missing_children, total_children) = child_counts(tx, &task)?;
            let manifest = manifest_rows(tx, &task, 65)?;
            let cycle = crate::repositories::board_workshop::cycle(tx, &scope.root)?;
            let coverage = crate::repositories::coverage::view_rows(tx, &scope.root, cycle)?;
            Ok(DeliveryPreflight {
                task,
                missing_children,
                total_children,
                manifest,
                coverage,
            })
        })
    }
}
