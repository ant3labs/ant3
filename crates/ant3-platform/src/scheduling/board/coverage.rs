//! Per-goal obligations survive owner handoffs, never a new user request.
//! An opportunity is an obligation even when opened by a peer or an older client.
use super::*;
use serde::{Deserialize, Serialize};

#[derive(Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum CoverageStatus {
    Open,
    Delegate,
    Supported,
    Limited,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Area {
    pub key: String,
    pub objective: String,
    pub status: CoverageStatus,
    pub evidence: String,
}

pub(super) fn view(tx: &Transaction<'_>, root: &str, start: i64) -> PResult<Value> {
    let mut stmt = tx.prepare(
        "SELECT gap_key,objective,status,evidence FROM board_coverage WHERE root_id=?1 AND cycle=?2
         UNION ALL SELECT o.gap_key,b.title,'open','' FROM board_opportunities o
         JOIN board_tasks b ON b.id=o.task_id WHERE o.root_id=?1 AND o.cycle=?2
         AND NOT EXISTS(SELECT 1 FROM board_coverage c WHERE c.root_id=?1 AND c.cycle=?2 AND c.gap_key=o.gap_key)
         ORDER BY 1")?;
    let mut areas = Vec::new();
    let mut unresolved = Vec::new();
    let mut limited = 0;
    for row in stmt.query_map(params![root, start], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
            r.get::<_, String>(3)?,
        ))
    })? {
        let (key, objective, status, evidence) = row?;
        match status.as_str() {
            "supported" => (),
            "limited" => limited += 1,
            _ => unresolved.push(key.clone()),
        }
        areas.push(json!({"key":key,"objective":objective,"status":status,"evidence":evidence}));
    }
    Ok(
        json!({"supported":areas.len()-unresolved.len()-limited,"limited":limited,
        "unresolved":unresolved,"areas":areas}),
    )
}

pub(crate) fn current(tx: &Transaction<'_>, root: &str) -> PResult<Value> {
    view(tx, root, workshop::cycle(tx, root)?)
}

pub(super) fn compact(view: &Value) -> Value {
    let mut result = view.clone();
    let areas = result["areas"].as_array_mut().unwrap();
    areas.sort_by_key(|a| matches!(a["status"].as_str(), Some("supported" | "limited")));
    let mut room = 4096usize;
    let total = areas.len();
    areas.retain(|a| {
        let size = a.to_string().len();
        if size > room {
            return false;
        }
        room -= size;
        true
    });
    let omitted = total - areas.len();
    result["omitted_areas"] = json!(omitted);
    result
}

pub(super) fn assess(
    tx: &Transaction<'_>,
    root: &str,
    start: i64,
    run: &str,
    areas: &[Area],
) -> PResult<Value> {
    use CoverageStatus::*;
    if areas.is_empty() || areas.len() > crate::limits::BOARD_SPLIT_CHILDREN {
        return Err(fault(400, "invalid_coverage_size"));
    }
    let mut keys = std::collections::BTreeSet::new();
    let mut recruited = Vec::new();
    for area in areas {
        let key = area.key.trim().to_lowercase();
        let objective = area.objective.trim();
        let evidence = area.evidence.trim();
        if key.is_empty()
            || key.len() > crate::limits::IDENTIFIER_BYTES
            || !keys.insert(key.clone())
            || objective.is_empty()
            || objective.len() > crate::limits::TASK_TITLE_BYTES
            || evidence.len() > 1024
            || (area.status != Open && evidence.is_empty())
        {
            return Err(fault(400, "invalid_coverage_area"));
        }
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
        if area.status == Delegate {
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
    if all["areas"].as_array().unwrap().len() > crate::limits::BOARD_SPLIT_CHILDREN {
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
