//! Per-goal obligations survive owner handoffs, never a new user request.
//! An opportunity is an obligation even when opened by a peer or an older client.
use super::*;

pub use ant3_core::protocol::board::{Area,CoverageStatus};

pub(super) fn view(tx: &Transaction<'_>, root: &str, start: i64) -> PResult<Value> {
    let mut stmt = tx.prepare(
        "SELECT gap_key,objective,status,evidence FROM board_coverage WHERE root_id=?1 AND cycle=?2
         UNION ALL SELECT o.gap_key,b.title,'open','' FROM board_opportunities o
         JOIN board_tasks b ON b.id=o.task_id WHERE o.root_id=?1 AND o.cycle=?2
         AND NOT EXISTS(SELECT 1 FROM board_coverage c WHERE c.root_id=?1 AND c.cycle=?2 AND c.gap_key=o.gap_key)
         ORDER BY 1")?;
    let rows = stmt.query_map(params![root,start], |r| {
        Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?,r.get::<_,String>(3)?))
    })?.collect::<Result<Vec<_>,_>>()?;
    Ok(ant3_core::workshop::coverage::summary(rows))
}

pub(crate) fn current(tx: &Transaction<'_>, root: &str) -> PResult<Value> {
    view(tx, root, workshop::cycle(tx, root)?)
}

pub(super) use ant3_core::workshop::coverage::compact;

pub(super) fn assess(
    tx: &Transaction<'_>,
    root: &str,
    start: i64,
    run: &str,
    areas: &[Area],
) -> PResult<Value> {
    use CoverageStatus::*;
    let mut recruited = Vec::new();
    for area in ant3_core::workshop::coverage::normalize(areas)? {
        let key = area.key;
        let objective = area.objective;
        let evidence = area.evidence;
        let status = json!(area.status);
        if tx.execute(
            "INSERT INTO board_coverage(root_id,cycle,gap_key,objective,status,evidence)
            VALUES(?,?,?,?,?,?) ON CONFLICT(root_id,cycle,gap_key) DO UPDATE SET
            status=excluded.status,evidence=excluded.evidence WHERE objective=excluded.objective",
            params![root, start, key, objective, status.as_str(), evidence],
        )? == 0
        {
            return Err(fault(409, "coverage_objective_changed"));
        }
        if *area.status == Delegate {
            let input = PublishInput {
                title: objective.into(),
                instructions: format!("{objective}\n{evidence}"),
                acceptance: evidence.into(),
                verification: None,
                energy_budget: None,
            };
            recruited.push(workshop::open(tx, root, start, run, &key, input)?);
        }
    }
    let all = view(tx, root, start)?;
    if all["areas"].as_array().unwrap().len() > ant3_core::limits::BOARD_SPLIT_CHILDREN {
        return Err(fault(409, "coverage_capacity_exhausted"));
    }
    let changes: Vec<_> = areas
        .iter()
        .take(8)
        .map(|a| json!({"key":a.key,"status":a.status}))
        .collect();
    workshop::signal(
        tx,
        root,
        run,
        "coverage",
        json!({"changes":changes,"more":areas.len()>8,
        "supported":all["supported"],"limited":all["limited"],"remaining":all["unresolved"].as_array().unwrap().len()}),
    )?;
    let mut response = json!({"coverage":compact(&all),"recruited":recruited});
    if !all["unresolved"].as_array().unwrap().is_empty() && demand::allowed(&Settings::load(tx)?) && !workshop::active(tx, root)? {
        let budget = Store::split_budget(tx, root, 0)?;
        if budget["estimated_child_capacity"] != 0
            && budget["remaining_energy"].as_i64().unwrap_or_default() > 0
        {
            response["parallel_review"] = json!({"budget":budget,
                "decision":"Independent read-only checks can attract peers. To request help, use recruit with gap_key and command_key if the expected gain justifies the cost. Keep coupled work local."});
        }
    }
    Ok(response)
}
