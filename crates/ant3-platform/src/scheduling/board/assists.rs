//! Small evidence checks can move between live peers without creating a run.
//! Ownership of side effects and acceptance remains with the original agent.
use super::*;

fn key(value: &str) -> PResult<String> {
    let k = value.trim().to_lowercase();
    if k.is_empty() || k.len() > ant3_plugin_api::identity::IDENTIFIER_BYTES {
        return Err(fault(400, "invalid_gap_key"));
    }
    Ok(k)
}

pub(super) fn list(tx: &Transaction<'_>, root: &str, start: i64) -> PResult<Vec<Value>> {
    let mut stmt = tx.prepare(
        "SELECT a.gap_key,c.objective,r.id FROM board_assists a
        JOIN board_coverage c USING(root_id,cycle,gap_key)
        LEFT JOIN runs r ON r.id=a.taken_by AND r.state='running' AND r.cancel_requested=0
        WHERE a.root_id=? AND a.cycle=? AND c.status='open' ORDER BY a.rowid",
    )?;
    Ok(stmt
        .query_map(params![root, start], |r| {
            Ok(json!({"key":r.get::<_,String>(0)?,
        "objective":r.get::<_,String>(1)?,"taken_by":r.get::<_,Option<String>>(2)?}))
        })?
        .collect::<Result<_, _>>()?)
}

pub(super) fn offer(
    tx: &Transaction<'_>,
    root: &str,
    start: i64,
    run: &str,
    gap: &str,
    title: &str,
) -> PResult<Value> {
    let gap = key(gap)?;
    let title = title.trim();
    if title.is_empty() || title.len() > ant3_core::limits::TASK_TITLE_BYTES {
        return Err(fault(400, "invalid_assist_title"));
    }
    let view = coverage::view(tx, root, start)?;
    let areas = view["areas"].as_array().unwrap();
    if areas.len() >= ant3_core::limits::BOARD_SPLIT_CHILDREN || areas.iter().any(|a| a["key"] == gap) {
        return Err(fault(409, "assist_requires_new_gap"));
    }
    tx.execute(
        "INSERT INTO board_coverage(root_id,cycle,gap_key,objective,status,evidence)
        VALUES(?,?,?,?,'open','')",
        params![root, start, gap, title],
    )?;
    tx.execute(
        "INSERT INTO board_assists(root_id,cycle,gap_key,offered_by) VALUES(?,?,?,?)",
        params![root, start, gap, run],
    )?;
    let data = json!({"key":gap,"objective":title,"read_only":true});
    workshop::signal(tx, root, run, "offered", data.clone())?;
    Ok(data)
}

pub(super) fn take(
    tx: &Transaction<'_>,
    root: &str,
    start: i64,
    run: &str,
    gap: &str,
    release: bool,
) -> PResult<Value> {
    let gap = key(gap)?;
    let changed=tx.execute("UPDATE board_assists SET taken_by=CASE WHEN ?5 THEN NULL ELSE ?4 END
        WHERE root_id=?1 AND cycle=?2 AND gap_key=?3 AND
        EXISTS(SELECT 1 FROM board_coverage WHERE root_id=?1 AND cycle=?2 AND gap_key=?3 AND status='open')
        AND ((?5 AND taken_by=?4) OR (NOT ?5 AND (taken_by=?4 OR NOT EXISTS(
            SELECT 1 FROM runs WHERE id=taken_by AND state='running' AND cancel_requested=0))))",
        params![root,start,gap,run,release])?;
    if changed == 0 {
        return Err(fault(409, "assist_not_available"));
    }
    let data = json!({"key":gap,"read_only":true,"claimed":!release});
    workshop::signal(
        tx,
        root,
        run,
        if release { "released" } else { "taken" },
        data.clone(),
    )?;
    Ok(data)
}

// Only a material update tied to an existing obligation can invalidate it.
pub(super) fn revisit(
    tx: &Transaction<'_>,
    root: &str,
    run: &str,
    gap: Option<&str>,
    reason: &str,
) -> PResult<Value> {
    let start = workshop::cycle(tx, root)?;
    let gap = match gap {
        Some(k) => key(k)?,
        None => {
            let own:Option<String>=tx.query_row("SELECT o.gap_key FROM board_opportunities o
                JOIN board_tasks b ON b.id=o.task_id WHERE o.root_id=? AND o.cycle=? AND b.run_id=?",
                params![root,start,run],|r|r.get(0)).optional()?;
            let Some(k) = own else { return Ok(Value::Null) };
            k
        }
    };
    let reason = reason.trim();
    if reason.is_empty() || reason.len() > 1024 {
        return Err(fault(400, "invalid_recheck_reason"));
    }
    let changed = tx.execute(
        "UPDATE board_coverage SET status='open',evidence=?4 WHERE root_id=?1
        AND cycle=?2 AND gap_key=?3 AND status IN ('supported','limited')",
        params![root, start, gap, reason],
    )?;
    if changed == 0 {
        return Ok(json!({"reopened":false,"key":gap}));
    }
    let data = json!({"key":gap,"reopened":true,"reason":reason});
    workshop::signal(tx, root, run, "reopened", data.clone())?;
    Ok(data)
}
