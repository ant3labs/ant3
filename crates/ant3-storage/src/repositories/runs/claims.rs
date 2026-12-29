use super::*;

pub fn claim_candidate_tx(
    tx: &Transaction<'_>,
    at: i64,
    remote: bool,
    replacement: Option<&str>,
    workspace: bool,
) -> PResult<Option<ClaimCandidate>> {
    Ok(tx.query_row(
        "SELECT r.id,r.instance_id,m.task_id,r.input,i.snapshot,coalesce(w.resume_count,0),
                r.state,json_extract(r.report,'$.question.id'),
                coalesce(json_extract(r.report,'$.operator_paused'),0)
                    OR coalesce(json_extract(r.report,'$.wait.operator_requested'),0),
                json_extract(r.report,'$.wait.reason'),
                json_extract(r.report,'$.wait.queued_at_ms')
         FROM runs r JOIN instances i ON i.id=r.instance_id
         LEFT JOIN run_waits w ON w.run_id=r.id LEFT JOIN board_members m ON m.run_id=r.id
         LEFT JOIN board_tasks t ON t.id=m.task_id LEFT JOIN board_evidence_sources src ON src.task_id=t.id
         LEFT JOIN board_required_tools req ON req.task_id=t.id
         LEFT JOIN board_portable_tasks portable ON portable.task_id=t.id
              AND coalesce(json_extract(i.snapshot,'$.configuration.agent_only'),0)=0
              AND (NOT ?2 OR req.task_id IS NULL OR ?4)
              AND (t.state='pending' OR (t.state='running' AND t.run_id=r.id))
              AND r.state='queued' AND r.cancel_requested=0 AND w.run_id IS NULL
              AND (NOT EXISTS(SELECT 1 FROM remote_run_dispatches d WHERE d.run_id=r.id)
                   OR (?3 IS NOT NULL AND EXISTS(SELECT 1 FROM run_leases l WHERE l.run_id=r.id
                       AND (l.worker_id<>?3 OR src.worker_id=?3) AND l.generation<3
                       AND l.expires_at IS NULL)))
              AND NOT EXISTS(SELECT 1 FROM board_task_attachments a WHERE a.task_id=t.root_id)
              AND NOT EXISTS(SELECT 1 FROM board_tasks child WHERE child.parent_id=t.id)
         WHERE (r.state='queued' OR (r.state='waiting' AND r.cancel_requested=0
                AND coalesce(w.wake_at,json_extract(r.report,'$.question.expires_at'))<=?1))
           AND NOT EXISTS(SELECT 1 FROM runs active
                WHERE active.instance_id=r.instance_id AND active.id<>r.id
                  AND active.state IN ('running','waiting'))
           AND (src.worker_id IS NULL OR (src.worker_id=?3 AND portable.task_id IS NOT NULL
                AND r.created_at>?1-180000
                AND NOT EXISTS(SELECT 1 FROM run_leases l WHERE l.run_id=r.id AND l.generation>=3)))
           AND CASE WHEN ?2 THEN portable.task_id IS NOT NULL ELSE portable.task_id IS NULL
             OR NOT EXISTS(SELECT 1 FROM remote_worker_polls
                WHERE available_until>?1 AND (req.task_id IS NULL OR worker_id LIKE 'workspace:%')) END
         ORDER BY COALESCE((SELECT count(*) FROM board_members bm JOIN runs rr ON rr.id=bm.run_id
                              WHERE bm.root_id=m.root_id AND rr.state='running'),0),
                  CASE r.state WHEN 'waiting' THEN w.wake_at ELSE r.created_at END,r.rowid LIMIT 1",
        params![at, remote, replacement, workspace],
        |row| Ok((
            row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?,
            row.get(5)?, row.get(6)?, row.get(7)?, row.get(8)?, row.get(9)?, row.get(10)?,
        )),
    ).optional()?)
}
