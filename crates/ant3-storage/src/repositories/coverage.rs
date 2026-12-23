//! Storage-owned coverage and peer-assistance persistence.
use crate::PResult;
use rusqlite::{OptionalExtension, Transaction, params};

pub fn view_rows(
    tx: &Transaction<'_>,
    root: &str,
    cycle: i64,
) -> PResult<Vec<(String, String, String, String)>> {
    let mut statement = tx.prepare(
        "SELECT gap_key,objective,status,evidence FROM board_coverage WHERE root_id=?1 AND cycle=?2
         UNION ALL SELECT o.gap_key,b.title,'open','' FROM board_opportunities o
         JOIN board_tasks b ON b.id=o.task_id WHERE o.root_id=?1 AND o.cycle=?2
         AND NOT EXISTS(SELECT 1 FROM board_coverage c WHERE c.root_id=?1 AND c.cycle=?2 AND c.gap_key=o.gap_key)
         ORDER BY 1",
    )?;
    statement
        .query_map(params![root, cycle], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
        })?
        .collect::<Result<Vec<_>, _>>()
        .map_err(Into::into)
}

impl crate::Database {
    pub fn coverage_rows(
        &self,
        root: &str,
        cycle: i64,
    ) -> PResult<Vec<(String, String, String, String)>> {
        self.transaction(|tx| view_rows(tx, root, cycle))
    }
}

pub fn upsert_coverage(
    tx: &Transaction<'_>,
    root: &str,
    cycle: i64,
    key: &str,
    objective: &str,
    status: &str,
    evidence: &str,
) -> PResult<bool> {
    Ok(tx.execute(
        "INSERT INTO board_coverage(root_id,cycle,gap_key,objective,status,evidence)
         VALUES(?,?,?,?,?,?) ON CONFLICT(root_id,cycle,gap_key) DO UPDATE SET
         status=excluded.status,evidence=excluded.evidence WHERE objective=excluded.objective",
        params![root, cycle, key, objective, status, evidence],
    )? != 0)
}

pub fn assist_rows(
    tx: &Transaction<'_>,
    root: &str,
    cycle: i64,
) -> PResult<Vec<(String, String, Option<String>)>> {
    let mut statement = tx.prepare(
        "SELECT a.gap_key,c.objective,r.id FROM board_assists a
         JOIN board_coverage c USING(root_id,cycle,gap_key)
         LEFT JOIN runs r ON r.id=a.taken_by AND r.state='running' AND r.cancel_requested=0
         WHERE a.root_id=? AND a.cycle=? AND c.status='open' ORDER BY a.rowid",
    )?;
    statement
        .query_map(params![root, cycle], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        })?
        .collect::<Result<Vec<_>, _>>()
        .map_err(Into::into)
}

pub fn offer_assist(
    tx: &Transaction<'_>,
    root: &str,
    cycle: i64,
    gap: &str,
    title: &str,
    run: &str,
) -> PResult<()> {
    tx.execute("INSERT INTO board_coverage(root_id,cycle,gap_key,objective,status,evidence) VALUES(?,?,?,?,'open','')", params![root,cycle,gap,title])?;
    tx.execute(
        "INSERT INTO board_assists(root_id,cycle,gap_key,offered_by) VALUES(?,?,?,?)",
        params![root, cycle, gap, run],
    )?;
    Ok(())
}

pub fn take_assist(
    tx: &Transaction<'_>,
    root: &str,
    cycle: i64,
    gap: &str,
    run: &str,
    release: bool,
) -> PResult<usize> {
    Ok(tx.execute(
        "UPDATE board_assists SET taken_by=CASE WHEN ?5 THEN NULL ELSE ?4 END
         WHERE root_id=?1 AND cycle=?2 AND gap_key=?3
         AND EXISTS(SELECT 1 FROM board_coverage WHERE root_id=?1 AND cycle=?2 AND gap_key=?3 AND status='open')
         AND ((?5 AND taken_by=?4) OR (NOT ?5 AND (taken_by=?4 OR NOT EXISTS(
             SELECT 1 FROM runs WHERE id=taken_by AND state='running' AND cancel_requested=0))))",
        params![root,cycle,gap,run,release],
    )?)
}

pub fn own_opportunity(
    tx: &Transaction<'_>,
    root: &str,
    cycle: i64,
    run: &str,
) -> PResult<Option<String>> {
    Ok(tx.query_row(
        "SELECT o.gap_key FROM board_opportunities o JOIN board_tasks b ON b.id=o.task_id WHERE o.root_id=? AND o.cycle=? AND b.run_id=?",
        params![root,cycle,run], |row| row.get(0),
    ).optional()?)
}

pub fn reopen(
    tx: &Transaction<'_>,
    root: &str,
    cycle: i64,
    gap: &str,
    reason: &str,
) -> PResult<usize> {
    Ok(tx.execute(
        "UPDATE board_coverage SET status='open',evidence=?4 WHERE root_id=?1 AND cycle=?2 AND gap_key=?3 AND status IN ('supported','limited')",
        params![root,cycle,gap,reason],
    )?)
}
