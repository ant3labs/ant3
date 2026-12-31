//! Storage-owned workshop board projections and state transitions.
use crate::PResult;
use rusqlite::{OptionalExtension, Transaction, params};
use serde_json::{Value, json};

pub fn cycle(tx: &Transaction<'_>, root: &str) -> PResult<i64> {
    Ok(tx.query_row(
        "SELECT coalesce(max(seq),0) FROM events WHERE subject=? AND kind IN ('board.task_reviewed','task.input_received') AND ((kind='board.task_reviewed' AND json_extract(body,'$.decision')='changes_requested') OR (kind='task.input_received' AND json_extract(body,'$.mode')='continuation'))",
        [root], |row| row.get(0))?)
}

pub fn goal_view(tx: &Transaction<'_>, root: &str) -> PResult<Value> {
    let start = cycle(tx, root)?;
    let items = gaps(tx, root, start)?;
    let (instructions, acceptance, split) = root_details(tx, root, start)?;
    let areas = crate::repositories::coverage::view_rows(tx, root, start)?;
    let mut supported = 0;
    let mut limited = 0;
    let mut unresolved = Vec::new();
    let coverage_areas = areas
        .iter()
        .map(|(key, objective, status, evidence)| {
            match status.as_str() {
                "supported" => supported += 1,
                "limited" => limited += 1,
                _ => unresolved.push(key.clone()),
            }
            serde_json::json!({
                "key": key,
                "objective": objective,
                "status": status,
                "evidence": evidence,
            })
        })
        .collect::<Vec<_>>();
    let mut view = serde_json::json!({
        "id": root,
        "mode": if !items.is_empty() {
            "swarm"
        } else if split {
            "fork_join"
        } else {
            "solo"
        },
        "has_split": split,
        "can_recruit": recruitment_open(tx, root, start)?,
    });
    if !areas.is_empty() {
        let assists = crate::repositories::coverage::assist_rows(tx, root, start)?
            .into_iter()
            .map(|(key, objective, taken_by)| {
                serde_json::json!({"key":key,"objective":objective,"taken_by":taken_by})
            })
            .collect::<Vec<_>>();
        if !assists.is_empty() {
            view["assists"] = serde_json::json!(assists);
        }
        view["coverage"] = compact_coverage(serde_json::json!({
            "supported": supported,
            "limited": limited,
            "unresolved": unresolved,
            "areas": coverage_areas,
        }));
        view["mode"] = serde_json::json!("swarm");
    }
    if !items.is_empty() {
        view["goal"] = serde_json::json!(instructions);
        view["acceptance"] = serde_json::json!(acceptance);
        view["opportunities"] = serde_json::json!(items.into_iter().map(|(task_id, key, title, state, error, run_id)| {
            serde_json::json!({"task_id":task_id,"key":key,"title":title,"state":state,"error":error,"run_id":run_id})
        }).collect::<Vec<_>>());
    }
    Ok(view)
}

fn compact_coverage(mut view: Value) -> Value {
    let Some(areas) = view["areas"].as_array_mut() else {
        return view;
    };
    areas.sort_by_key(|area| matches!(area["status"].as_str(), Some("supported" | "limited")));
    let total = areas.len();
    let mut room = 4096usize;
    areas.retain(|area| {
        let size = area.to_string().len();
        if size > room {
            return false;
        }
        room -= size;
        true
    });
    view["omitted_areas"] = serde_json::json!(total - areas.len());
    view
}

pub fn budget_inputs(tx: &Transaction<'_>, root: &str) -> PResult<(i64, Option<i64>, i64)> {
    let (budget, reserved, spent, refunded) = crate::repositories::energy::balance(tx, root)?;
    let (average, pending) = crate::repositories::energy::split_usage(tx, root)?;
    Ok((budget + refunded - spent - reserved, average, pending))
}

pub fn gap_views(tx: &Transaction<'_>, root: &str, cycle: i64) -> PResult<Vec<Value>> {
    Ok(gaps(tx, root, cycle)?
        .into_iter()
        .map(|(task_id, key, title, state, error, run_id)| {
            serde_json::json!({
                "task_id": task_id,
                "key": key,
                "title": title,
                "state": state,
                "error": error,
                "run_id": run_id,
            })
        })
        .collect())
}

pub fn change_counts(tx: &Transaction<'_>, root: &str, start: i64) -> PResult<(usize, usize)> {
    Ok(tx.query_row("SELECT count(*) FILTER(WHERE json_extract(body,'$.change')='note'),count(*) FILTER(WHERE json_extract(body,'$.change')='artifact') FROM events WHERE subject=? AND kind='board.workshop' AND seq>?", params![root,start], |row| Ok((row.get(0)?,row.get(1)?)))?)
}

pub fn relay_progress(
    tx: &Transaction<'_>,
    message: &str,
    task: &str,
    at: i64,
    before: i64,
) -> PResult<Option<String>> {
    Ok(tx.query_row("UPDATE board_tasks SET progress_message=?1,progress_run_id=run_id,progress_updated_at=?2 WHERE id=?3 AND state IN ('running','waiting') AND run_id IS NOT NULL AND progress_message IS NOT ?1 AND coalesce(progress_updated_at,0)<=?4 RETURNING run_id", params![message,at,task,before], |row| row.get(0)).optional()?)
}

pub fn publication_root(tx: &Transaction<'_>, run: &str) -> PResult<Option<String>> {
    Ok(tx
        .query_row(
            "SELECT root_id FROM board_members WHERE run_id=? AND claimed_task_id=root_id",
            [run],
            |row| row.get(0),
        )
        .optional()?)
}

pub fn stale_publication(tx: &Transaction<'_>, root: &str, start: i64, run: &str) -> PResult<bool> {
    Ok(tx.query_row("SELECT EXISTS(SELECT 1 FROM events e JOIN board_coverage c ON c.root_id=e.subject AND c.cycle=?2 AND c.gap_key=json_extract(e.body,'$.data.key') WHERE e.subject=?1 AND e.kind='board.workshop' AND c.status='open' AND json_extract(e.body,'$.change')='reopened' AND e.seq>(SELECT max(seq) FROM events WHERE subject=?1 AND seq>?2 AND kind='board.workshop' AND json_extract(body,'$.change')='converging' AND json_extract(body,'$.source_run_id')=?3))", params![root,start,run], |row| row.get(0))?)
}

pub fn closing(tx: &Transaction<'_>, root: &str, start: i64) -> PResult<bool> {
    Ok(tx.query_row("SELECT coalesce((SELECT json_extract(body,'$.change')='converging' FROM events WHERE subject=? AND seq>? AND kind='board.workshop' AND json_extract(body,'$.change') IN ('converging','reopened') ORDER BY seq DESC LIMIT 1),0)", params![root,start], |row| row.get(0))?)
}

pub fn opportunities_active(tx: &Transaction<'_>, root: &str, cycle: i64) -> PResult<bool> {
    Ok(tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM board_opportunities WHERE root_id=? AND cycle=?)",
        params![root, cycle],
        |row| row.get(0),
    )?)
}

pub type GapRow = (
    String,
    String,
    String,
    String,
    Option<String>,
    Option<String>,
);
pub fn gaps(tx: &Transaction<'_>, root: &str, cycle: i64) -> PResult<Vec<GapRow>> {
    let mut statement=tx.prepare("SELECT o.task_id,o.gap_key,b.title,b.state,b.error,b.run_id FROM board_opportunities o JOIN board_tasks b ON b.id=o.task_id WHERE o.root_id=? AND o.cycle=? ORDER BY b.created_at,b.rowid")?;
    statement
        .query_map(params![root, cycle], |row| {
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

fn root_details(tx: &Transaction<'_>, root: &str, cycle: i64) -> PResult<(String, String, bool)> {
    Ok(tx.query_row("SELECT instructions,acceptance,EXISTS(SELECT 1 FROM events WHERE subject=?1 AND kind='board.task_split' AND seq>?2) FROM board_tasks WHERE id=?1", params![root,cycle], |row| Ok((row.get(0)?,row.get(1)?,row.get(2)?)))?)
}

// A split Run activates staged work when it finishes. Do not open a second
// coordination path while the parent still depends on that work. Once the
// fixed contributions settle, the integration Run may delegate new gaps.
fn recruitment_open(tx: &Transaction<'_>, root: &str, cycle: i64) -> PResult<bool> {
    if closing(tx, root, cycle)? {
        return Ok(false);
    }
    Ok(tx.query_row(
        "SELECT g.collaboration AND NOT EXISTS (
            SELECT 1 FROM board_tasks child WHERE child.parent_id=g.id
                AND child.source_run_id IS NOT NULL
                AND child.state IN ('staged','pending','running','waiting')
         ) FROM board_tasks g WHERE g.id=?",
        [root],
        |row| row.get(0),
    )?)
}

pub fn delete_assist(tx: &Transaction<'_>, root: &str, cycle: i64, gap: &str) -> PResult<()> {
    tx.execute(
        "DELETE FROM board_assists WHERE root_id=? AND cycle=? AND gap_key=?",
        params![root, cycle, gap],
    )?;
    Ok(())
}
pub fn insert_opportunity(
    tx: &Transaction<'_>,
    task: &str,
    root: &str,
    cycle: i64,
    gap: &str,
    run: &str,
) -> PResult<()> {
    tx.execute("INSERT INTO board_opportunities(task_id,root_id,cycle,gap_key,opened_by) VALUES(?,?,?,?,?)", params![task,root,cycle,gap,run])?;
    Ok(())
}
pub fn task_owned(tx: &Transaction<'_>, task: &str, run: &str) -> PResult<bool> {
    Ok(tx.query_row("SELECT EXISTS(SELECT 1 FROM board_tasks b JOIN board_tasks g ON g.id=b.root_id WHERE b.id=? AND b.state='running' AND b.run_id=? AND g.collaboration=1)", params![task,run], |row| row.get(0))?)
}
pub fn mark_portable(tx: &Transaction<'_>, task: &str) -> PResult<()> {
    tx.execute(
        "INSERT INTO board_portable_tasks(task_id) VALUES(?)",
        [task],
    )?;
    Ok(())
}
pub fn pending_unassigned(tx: &Transaction<'_>, task: &str) -> PResult<bool> {
    Ok(tx.query_row(
        "SELECT state='pending' AND route_state='unassigned' FROM board_tasks WHERE id=?",
        [task],
        |row| row.get(0),
    )?)
}
pub fn member_root(tx: &Transaction<'_>, run: &str) -> PResult<Option<String>> {
    Ok(tx.query_row("SELECT m.root_id FROM board_members m JOIN board_tasks g ON g.id=m.root_id WHERE m.run_id=? AND m.claimed_task_id IS NOT NULL AND g.collaboration=1", [run], |row| row.get(0)).optional()?)
}
pub fn workshop_events(
    tx: &Transaction<'_>,
    root: &str,
    start: i64,
    run: &str,
) -> PResult<Vec<(i64, String)>> {
    let mut s=tx.prepare("SELECT seq,body FROM events WHERE subject=?1 AND kind='board.workshop' AND seq>?2 AND json_extract(body,'$.source_run_id')!=?3 ORDER BY seq ASC LIMIT 9")?;
    s.query_map(params![root, start, run], |row| {
        Ok((row.get(0)?, row.get(1)?))
    })?
    .collect::<Result<Vec<_>, _>>()
    .map_err(Into::into)
}
pub struct SwarmWait {
    pub seq: i64,
    pub settled: usize,
    pub wait_for_all: bool,
}

pub fn swarm_wait(tx: &Transaction<'_>, root: &str, cycle: i64) -> PResult<Option<SwarmWait>> {
    Ok(tx.query_row(
        "SELECT e.seq,json_extract(e.body,'$.settled'),coalesce(json_extract(e.body,'$.wait_for_all'),0)
         FROM events e JOIN board_tasks t ON t.id=e.subject
         WHERE t.id=? AND t.state='waiting' AND e.seq>? AND e.kind='board.swarm_wait'
           AND json_extract(e.body,'$.source_run_id')=t.run_id
         ORDER BY e.seq DESC LIMIT 1",
        params![root,cycle], |row| Ok(SwarmWait { seq:row.get(0)?,settled:row.get(1)?,wait_for_all:row.get(2)? }),
    ).optional()?)
}
pub fn workshop_changed(tx: &Transaction<'_>, root: &str, seq: i64) -> PResult<bool> {
    Ok(tx.query_row("SELECT EXISTS(SELECT 1 FROM events WHERE subject=? AND seq>? AND kind='board.workshop' AND json_extract(body,'$.change') IN ('note','artifact','conflict','reopened','offered'))", params![root,seq], |row| row.get(0))?)
}

pub fn signal_tx(
    tx: &Transaction<'_>,
    root: &str,
    run: &str,
    kind: &str,
    data: &Value,
    at: i64,
) -> PResult<()> {
    if matches!(kind, "note" | "conflict" | "artifact" | "progress")
        && opportunities_active(tx, root, cycle(tx, root)?)?
    {
        let detail = data["excerpt"]
            .as_str()
            .or_else(|| data["name"].as_str())
            .unwrap_or_default();
        let reason = format!(
            "New peer {kind}: {}",
            detail.chars().take(200).collect::<String>()
        );
        reopen_signal(tx, root, run, None, &reason, at)?;
        if matches!(kind, "note" | "conflict")
            && let Some(key) = data["key"].as_str()
            && !key.trim().is_empty()
        {
            reopen_signal(tx, root, run, Some(key), &reason, at)?;
        }
    }
    let mut throttle = 0;
    let milestone = match kind {
        "reopened" => Some("收到新证据，正在复核相关结论。".to_owned()),
        "opened" => Some(format!(
            "已开放协作任务「{}」。",
            data["title"]
                .as_str()
                .unwrap_or_default()
                .chars()
                .filter(|c| !c.is_control())
                .take(64)
                .collect::<String>()
        )),
        "note" | "conflict" | "artifact" if opportunities_active(tx, root, cycle(tx, root)?)? => {
            let (notes, files) = change_counts(tx, root, cycle(tx, root)?)?;
            if (kind == "note" && notes > 0) || (kind == "artifact" && files > 0) {
                throttle = 10_000;
            }
            Some(match kind {
                "note" => format!("工作坊已收到 {} 次证据更新，待核对。", notes + 1),
                "artifact" => format!("工作坊已收到 {} 份文件，待核对。", files + 1),
                _ => "共享记录存在分歧，待核对。".to_owned(),
            })
        }
        "coverage" => Some(format!(
            "已核实 {} 项，{} 项待核实，{} 项有局限。",
            data["supported"], data["remaining"], data["limited"]
        )),
        "converging" => Some("已检查目标覆盖情况，正在整理交付内容。".to_owned()),
        _ => None,
    };
    if let Some(message) = milestone
        && let Some(owner) = relay_progress(tx, &message, root, at, at - throttle)?
    {
        crate::repositories::events::append_tx(
            tx,
            "board.progress_updated",
            root,
            &json!({"run_id":owner,"message":message,"updated_at":at,"milestone":kind}),
            at,
        )?;
    }
    crate::repositories::events::append_tx(
        tx,
        "board.workshop",
        root,
        &json!({"source_run_id":run,"change":kind,"data":data}),
        at,
    )
}

pub struct WorkshopAssistCommand<'a> {
    pub run: &'a str,
    pub kind: &'a str,
    pub gap: &'a str,
    pub title: Option<&'a str>,
    pub scope: &'a str,
    pub key: &'a str,
    pub fingerprint: &'a str,
    pub max_areas: usize,
    pub max_title_bytes: usize,
    pub at: i64,
}

pub struct WorkshopRecruitCommand<'a> {
    pub run: &'a str,
    pub root: &'a str,
    pub cycle: i64,
    pub gap: &'a str,
    pub probe_objective: Option<&'a str>,
    pub title: &'a str,
    pub instructions: &'a str,
    pub acceptance: &'a str,
    pub trace_amount: f64,
    pub trace_strength: f64,
    pub scope: &'a str,
    pub key: &'a str,
    pub fingerprint: &'a str,
    pub at: i64,
}

pub struct WorkshopChallengeCommand<'a> {
    pub run: &'a str,
    pub gap: &'a str,
    pub reason: &'a str,
    pub scope: &'a str,
    pub key: &'a str,
    pub fingerprint: &'a str,
    pub at: i64,
}

pub struct WorkshopOpening {
    pub gap: String,
    pub title: String,
    pub instructions: String,
    pub acceptance: String,
    pub required_tools: Vec<String>,
    pub portable: bool,
}

pub struct WorkshopOpenCommand<'a> {
    pub run: &'a str,
    pub root: &'a str,
    pub cycle: i64,
    pub max_children: usize,
    pub remaining_energy: i64,
    pub estimated_child_capacity: i64,
    pub scope: &'a str,
    pub key: &'a str,
    pub fingerprint: &'a str,
    pub at: i64,
}

pub struct WorkshopConvergeCommand<'a> {
    pub run: &'a str,
    pub root: &'a str,
    pub cycle: i64,
    pub reason: &'a str,
    pub scope: &'a str,
    pub key: &'a str,
    pub fingerprint: &'a str,
    pub at: i64,
}

pub struct WorkshopAssessArea {
    pub key: String,
    pub objective: String,
    pub status: String,
    pub evidence: String,
}

pub struct WorkshopAssessCommand<'a> {
    pub run: &'a str,
    pub root: &'a str,
    pub cycle: i64,
    pub areas: Vec<WorkshopAssessArea>,
    pub reason: Option<&'a str>,
    pub budget: Value,
    pub collaboration_allowed: bool,
    pub max_children: usize,
    pub scope: &'a str,
    pub key: &'a str,
    pub fingerprint: &'a str,
    pub at: i64,
}

pub struct BoardProgressCommand<'a> {
    pub run: &'a str,
    pub message: &'a str,
    pub scope: &'a str,
    pub key: &'a str,
    pub fingerprint: &'a str,
    pub max_progress_bytes: usize,
    pub at: i64,
}

fn open_assess_opportunity(
    tx: &Transaction<'_>,
    command: &WorkshopAssessCommand<'_>,
    area: &WorkshopAssessArea,
) -> PResult<Value> {
    let existing = gaps(tx, command.root, command.cycle)?
        .into_iter()
        .find(|(_, gap, _, _, _, _)| gap == &area.key);
    if let Some((task_id, gap, title, state, error, run_id)) = existing {
        return Ok(serde_json::json!({
            "existing": {"task_id":task_id,"key":gap,"title":title,"state":state,"error":error,"run_id":run_id},
            "created": false
        }));
    }
    let areas = crate::repositories::coverage::view_rows(tx, command.root, command.cycle)?;
    if areas.iter().any(|(key, _, status, _)| {
        key == &area.key && matches!(status.as_str(), "supported" | "limited")
    }) {
        return Err(crate::fault(409, "coverage_reopen_required"));
    }
    if !areas.iter().any(|(key, _, _, _)| key == &area.key) && areas.len() >= command.max_children {
        return Err(crate::fault(409, "coverage_capacity_exhausted"));
    }
    if gaps(tx, command.root, command.cycle)?.len() >= command.max_children {
        return Err(crate::fault(409, "swarm_budget_exhausted"));
    }
    if crate::repositories::coverage::assist_rows(tx, command.root, command.cycle)?
        .iter()
        .any(|(key, _, taken_by)| key == &area.key && taken_by.is_some())
    {
        return Err(crate::fault(409, "assist_in_progress"));
    }
    if command.budget["remaining_energy"]
        .as_i64()
        .unwrap_or_default()
        <= 0
        || command.budget["estimated_child_capacity"]
            .as_i64()
            .unwrap_or_default()
            == 0
    {
        return Err(crate::fault(409, "swarm_budget_exhausted"));
    }
    let task = uuid::Uuid::new_v4().simple().to_string();
    let instructions = format!("{}\n{}", area.objective, area.evidence);
    crate::repositories::board_transitions::insert_task(
        tx,
        crate::repositories::board_transitions::TaskInsert {
            id: &task,
            root: command.root,
            parent: Some(command.root),
            title: &area.objective,
            instructions: &instructions,
            acceptance: &area.evidence,
            depth: 1,
            source: None,
            state: "pending",
            created_at: command.at,
        },
    )?;
    insert_opportunity(
        tx,
        &task,
        command.root,
        command.cycle,
        &area.key,
        command.run,
    )?;
    delete_assist(tx, command.root, command.cycle, &area.key)?;
    let opened = serde_json::json!({
        "task_id":task,
        "key":area.key,
        "title":area.objective,
        "created":true,
        "state":"pending"
    });
    signal_tx(tx, command.root, command.run, "opened", &opened, command.at)?;
    Ok(opened)
}

fn relay_progress_tx(
    tx: &Transaction<'_>,
    parent: &str,
    child: &str,
    message: &str,
    max_progress_bytes: usize,
    at: i64,
) -> PResult<()> {
    let Some((run, ancestor)) = crate::repositories::board::progress_owner(tx, parent)? else {
        return Ok(());
    };
    let summary = if opportunities_active(tx, parent, cycle(tx, parent)?)? {
        let (done, total) =
            crate::repositories::board::workshop_progress_counts(tx, parent, cycle(tx, parent)?)?;
        format!("集群已完成 {done}/{total} · {message}")
    } else {
        let (done, total) = crate::repositories::board::child_progress_counts(tx, parent, &run)?;
        format!("子任务已完成 {done}/{total} · {message}")
    };
    let mut summary = summary;
    summary.truncate(summary.floor_char_boundary(max_progress_bytes));
    if crate::repositories::board::update_progress(tx, parent, &run, &summary, at)? {
        crate::repositories::events::append_tx(
            tx,
            "board.progress_updated",
            parent,
            &serde_json::json!({"run_id":run,"child_task_id":child,"message":summary,"updated_at":at}),
            at,
        )?;
        if let Some(ancestor) = ancestor {
            relay_progress_tx(tx, &ancestor, parent, &summary, max_progress_bytes, at)?;
        }
    }
    Ok(())
}

fn check_open_scope(tx: &Transaction<'_>, command: &WorkshopOpenCommand<'_>) -> PResult<()> {
    use crate::repositories::board;
    let scope =
        board::scope(tx, command.run)?.ok_or_else(|| crate::fault(403, "board_claim_required"))?;
    if scope.state != "running" || scope.cancelled {
        return Err(crate::fault(403, "board_run_not_active"));
    }
    let root = board::task_base(tx, &scope.root)?
        .ok_or_else(|| crate::fault(404, "board_task_not_found"))?;
    if !matches!(
        root["state"].as_str(),
        Some("pending" | "running" | "waiting")
    ) {
        return Err(crate::fault(403, "board_root_not_active"));
    }
    let claimed = scope
        .claimed
        .as_deref()
        .ok_or_else(|| crate::fault(409, "board_claim_required"))?;
    if !task_owned(tx, claimed, command.run)? {
        return Err(crate::fault(409, "swarm_requires_active_collaboration"));
    }
    if scope.root != command.root || cycle(tx, command.root)? != command.cycle {
        return Err(crate::fault(409, "swarm_closed_or_split"));
    }
    if !recruitment_open(tx, command.root, command.cycle)? {
        return Err(crate::fault(409, "swarm_closed_or_split"));
    }
    Ok(())
}

// Rejections are evaluated before the first write so a batch can accept its
// other items. A storage failure aborts the whole transaction and receipt.
fn open_workshop_item(
    tx: &Transaction<'_>,
    command: &WorkshopOpenCommand<'_>,
    item: &WorkshopOpening,
) -> PResult<Value> {
    use crate::repositories::{board, board_transitions, coverage};
    let items = gaps(tx, command.root, command.cycle)?;
    if let Some((task_id, gap, title, state, error, run_id)) =
        items.iter().find(|(_, gap, _, _, _, _)| gap == &item.gap)
    {
        if board::task_tools(tx, task_id)? != item.required_tools {
            return Err(crate::fault(409, "board_requirements_conflict"));
        }
        return Ok(json!({
            "existing":{"task_id":task_id,"key":gap,"title":title,"state":state,"error":error,"run_id":run_id},
            "created":false,
        }));
    }
    let areas = coverage::view_rows(tx, command.root, command.cycle)?;
    if let Some((_, _, status, _)) = areas.iter().find(|(key, _, _, _)| key == &item.gap) {
        if status != "open" {
            return Err(crate::fault(409, "coverage_reopen_required"));
        }
    } else if areas.len() >= command.max_children {
        return Err(crate::fault(409, "coverage_capacity_exhausted"));
    }
    if coverage::assist_rows(tx, command.root, command.cycle)?
        .iter()
        .any(|(key, _, taken_by)| key == &item.gap && taken_by.is_some())
    {
        return Err(crate::fault(409, "assist_in_progress"));
    }
    if items.len() >= command.max_children
        || command.remaining_energy <= 0
        || command.estimated_child_capacity <= 0
    {
        return Err(crate::fault(409, "swarm_budget_exhausted"));
    }
    let task = uuid::Uuid::new_v4().simple().to_string();
    board_transitions::insert_task(
        tx,
        board_transitions::TaskInsert {
            id: &task,
            root: command.root,
            parent: Some(command.root),
            title: &item.title,
            instructions: &item.instructions,
            acceptance: &item.acceptance,
            depth: 1,
            source: None,
            state: "pending",
            created_at: command.at,
        },
    )?;
    if !item.required_tools.is_empty() {
        board::set_required_tools(tx, &task, &item.required_tools)?;
    }
    if item.portable {
        mark_portable(tx, &task)?;
    }
    insert_opportunity(
        tx,
        &task,
        command.root,
        command.cycle,
        &item.gap,
        command.run,
    )?;
    delete_assist(tx, command.root, command.cycle, &item.gap)?;
    let opened =
        json!({"task_id":task,"key":item.gap,"title":item.title,"created":true,"state":"pending"});
    signal_tx(tx, command.root, command.run, "opened", &opened, command.at)?;
    Ok(opened)
}

impl crate::Database {
    pub fn workshop_cycle(&self, root: &str) -> PResult<i64> {
        self.transaction(|tx| cycle(tx, root))
    }

    pub fn workshop_goal(&self, root: &str) -> PResult<Value> {
        self.transaction(|tx| goal_view(tx, root))
    }

    pub fn workshop_budget_inputs(&self, root: &str) -> PResult<(i64, Option<i64>, i64)> {
        self.transaction(|tx| budget_inputs(tx, root))
    }

    pub fn workshop_recruit_command(&self, command: WorkshopRecruitCommand<'_>) -> PResult<Value> {
        self.immediate_transaction(|tx| {
            if let Some(value) = crate::repositories::board_transitions::replay(
                tx,
                command.scope,
                command.key,
                command.fingerprint,
            )? {
                return Ok(value);
            }
            let scope = crate::repositories::board::scope(tx, command.run)?
                .ok_or_else(|| crate::fault(403, "board_claim_required"))?;
            if scope.state != "running" || scope.cancelled {
                return Err(crate::fault(403, "board_run_not_active"));
            }
            let root_state = crate::repositories::board::task_base(tx, &scope.root)?
                .and_then(|task| task["state"].as_str().map(str::to_owned))
                .ok_or_else(|| crate::fault(404, "board_task_not_found"))?;
            if ["failed", "blocked", "cancelled", "completed"].contains(&root_state.as_str()) {
                return Err(crate::fault(403, "board_root_not_active"));
            }
            let claimed = scope
                .claimed
                .as_deref()
                .ok_or_else(|| crate::fault(409, "board_claim_required"))?;
            if !task_owned(tx, claimed, command.run)? {
                return Err(crate::fault(409, "swarm_requires_active_collaboration"));
            }
            if scope.root != command.root
                || cycle(tx, command.root)? != command.cycle
                || !recruitment_open(tx, command.root, command.cycle)?
            {
                return Err(crate::fault(409, "swarm_closed_or_split"));
            }
            let areas = crate::repositories::coverage::view_rows(tx, command.root, command.cycle)?;
            let existing = gaps(tx, command.root, command.cycle)?
                .into_iter()
                .find(|(_, gap, _, _, _, _)| gap == command.gap);
            if let Some((task_id, gap, title, state, error, run_id)) = existing {
                return crate::repositories::board_transitions::receipt(
                    tx,
                    command.scope,
                    command.key,
                    command.fingerprint,
                    serde_json::json!({
                        "existing": {
                            "task_id": task_id,
                            "key": gap,
                            "title": title,
                            "state": state,
                            "error": error,
                            "run_id": run_id,
                        },
                        "created": false
                    }),
                );
            }
            let probe = if areas.is_empty() {
                let objective = command
                    .probe_objective
                    .ok_or_else(|| crate::fault(409, "open_check_required"))?;
                if crate::repositories::demand::probe_objective(
                    tx,
                    command.root,
                    command.cycle,
                    command.gap,
                    command.run,
                )?
                .as_deref()
                    != Some(objective)
                {
                    return Err(crate::fault(409, "open_check_required"));
                }
                true
            } else {
                areas
                    .iter()
                    .any(|(key, _, status, _)| key == command.gap && status == "open")
            };
            if !probe {
                return Err(crate::fault(409, "open_check_required"));
            }
            let task = uuid::Uuid::new_v4().simple().to_string();
            crate::repositories::board_transitions::insert_task(
                tx,
                crate::repositories::board_transitions::TaskInsert {
                    id: &task,
                    root: command.root,
                    parent: Some(command.root),
                    title: command.title,
                    instructions: command.instructions,
                    acceptance: command.acceptance,
                    depth: 1,
                    source: None,
                    state: "pending",
                    created_at: command.at,
                },
            )?;
            insert_opportunity(
                tx,
                &task,
                command.root,
                command.cycle,
                command.gap,
                command.run,
            )?;
            delete_assist(tx, command.root, command.cycle, command.gap)?;
            let opened = serde_json::json!({
                "task_id":task,
                "key":command.gap,
                "title":command.title,
                "created":true,
                "state":"pending"
            });
            signal_tx(tx, command.root, command.run, "opened", &opened, command.at)?;
            if command.trace_amount > 0.0 {
                let inserted = crate::repositories::events::append_ledger_tx(
                    tx,
                    "board.trace_deposited",
                    command.root,
                    Some(command.run),
                    &serde_json::json!({
                        "key":task,
                        "kind":"blocker",
                        "amount":command.trace_amount,
                        "strength":command.trace_strength,
                        "reason":"research",
                        "source_run_id":command.run
                    }),
                    command.at,
                )?;
                if inserted {
                    crate::repositories::traces::upsert(
                        tx,
                        command.root,
                        &task,
                        "blocker",
                        command.trace_strength,
                        command.at,
                    )?;
                }
            }
            crate::repositories::board_transitions::receipt(
                tx,
                command.scope,
                command.key,
                command.fingerprint,
                opened,
            )
        })
    }

    pub fn workshop_challenge_command(
        &self,
        command: WorkshopChallengeCommand<'_>,
    ) -> PResult<Value> {
        self.immediate_transaction(|tx| {
            if let Some(value) = crate::repositories::board_transitions::replay(
                tx,
                command.scope,
                command.key,
                command.fingerprint,
            )? {
                return Ok(value);
            }
            let scope = crate::repositories::board::scope(tx, command.run)?
                .ok_or_else(|| crate::fault(403, "board_claim_required"))?;
            if scope.state != "running" || scope.cancelled {
                return Err(crate::fault(403, "board_run_not_active"));
            }
            let root_state = crate::repositories::board::task_base(tx, &scope.root)?
                .and_then(|task| task["state"].as_str().map(str::to_owned))
                .ok_or_else(|| crate::fault(404, "board_task_not_found"))?;
            if ["failed", "blocked", "cancelled", "completed"].contains(&root_state.as_str()) {
                return Err(crate::fault(403, "board_root_not_active"));
            }
            let claimed = scope
                .claimed
                .as_deref()
                .ok_or_else(|| crate::fault(409, "board_claim_required"))?;
            if !task_owned(tx, claimed, command.run)? {
                return Err(crate::fault(409, "swarm_requires_active_collaboration"));
            }
            if command.gap.is_empty()
                || command.gap.len() > ant3_plugin_api::identity::IDENTIFIER_BYTES
            {
                return Err(crate::fault(400, "invalid_gap_key"));
            }
            if command.reason.is_empty() || command.reason.len() > 1024 {
                return Err(crate::fault(400, "invalid_recheck_reason"));
            }
            let root = scope.root;
            let cycle = cycle(tx, &root)?;
            let changed = crate::repositories::coverage::reopen(
                tx,
                &root,
                cycle,
                command.gap,
                command.reason,
            )?;
            let response = if changed == 0 {
                serde_json::json!({"reopened":false,"key":command.gap})
            } else {
                serde_json::json!({"key":command.gap,"reopened":true,"reason":command.reason})
            };
            if changed != 0 {
                signal_tx(tx, &root, command.run, "reopened", &response, command.at)?;
            }
            crate::repositories::board_transitions::receipt(
                tx,
                command.scope,
                command.key,
                command.fingerprint,
                response,
            )
        })
    }

    pub fn workshop_open_command(
        &self,
        mut command: WorkshopOpenCommand<'_>,
        items: Vec<(Value, PResult<WorkshopOpening>)>,
        batch: bool,
    ) -> PResult<Value> {
        self.immediate_transaction(|tx| {
            use crate::repositories::board_transitions::{receipt, replay};
            if let Some(value) = replay(tx, command.scope, command.key, command.fingerprint)? {
                return Ok(value);
            }
            check_open_scope(tx, &command)?;
            let mut results = Vec::with_capacity(items.len());
            for (index, (key, item)) in items.into_iter().enumerate() {
                let result = item.and_then(|item| open_workshop_item(tx, &command, &item));
                if !batch {
                    return receipt(tx, command.scope, command.key, command.fingerprint, result?);
                }
                let row = match result {
                    Ok(mut value) => {
                        let created = value["created"] == true;
                        if created {
                            command.estimated_child_capacity =
                                command.estimated_child_capacity.saturating_sub(1);
                        } else {
                            for field in ["task_id", "key", "state"] {
                                value[field] = value["existing"][field].clone();
                            }
                        }
                        value["status"] = json!(if created { "created" } else { "existing" });
                        value
                    }
                    Err(error) if error.0 == 400 || error.0 == 409 => {
                        json!({"key":key,"status":"rejected","error":error.1})
                    }
                    Err(error) => return Err(error),
                };
                let mut row = row;
                row["index"] = json!(index);
                results.push(row);
            }
            receipt(
                tx,
                command.scope,
                command.key,
                command.fingerprint,
                json!({"items":results}),
            )
        })
    }

    pub fn workshop_converge_command(
        &self,
        command: WorkshopConvergeCommand<'_>,
    ) -> PResult<Value> {
        self.immediate_transaction(|tx| {
            if let Some(value) = crate::repositories::board_transitions::replay(
                tx,
                command.scope,
                command.key,
                command.fingerprint,
            )? {
                return Ok(value);
            }
            let scope = crate::repositories::board::scope(tx, command.run)?
                .ok_or_else(|| crate::fault(403, "board_claim_required"))?;
            if scope.state != "running" || scope.cancelled {
                return Err(crate::fault(403, "board_run_not_active"));
            }
            let claimed = scope
                .claimed
                .as_deref()
                .ok_or_else(|| crate::fault(409, "board_claim_required"))?;
            if claimed != command.root {
                return Err(crate::fault(409, "swarm_goal_owner_required"));
            }
            if !task_owned(tx, claimed, command.run)? {
                return Err(crate::fault(409, "swarm_requires_active_collaboration"));
            }
            if scope.root != command.root
                || cycle(tx, command.root)? != command.cycle
                || !recruitment_open(tx, command.root, command.cycle)?
            {
                return Err(crate::fault(409, "swarm_closed_or_split"));
            }
            let mut view = goal_view(tx, command.root)?;
            let coverage = view["coverage"].take();
            let next_action = match coverage["unresolved"].as_array() {
                None => Some("Use assess to record material areas and their evidence before converging."),
                Some(unresolved) if !unresolved.is_empty() => {
                    Some("Assess unresolved keys with specific evidence or documented limits before converging.")
                }
                Some(_) => None,
            };
            if let Some(next_action) = next_action {
                let response = serde_json::json!({
                    "converged": false, "coverage": coverage, "next_action": next_action,
                });
                return crate::repositories::board_transitions::receipt(
                    tx, command.scope, command.key, command.fingerprint, response,
                );
            }
            let items = gaps(tx, command.root, command.cycle)?;
            let mut retired = 0;
            for (task, _, _, _, _, _) in items {
                if crate::repositories::board_workshop::pending_unassigned(tx, &task)? {
                    crate::repositories::board_transitions::settle(
                        tx,
                        &task,
                        "cancelled",
                        Some("goal_covered"),
                        command.at,
                    )?;
                    crate::repositories::events::append_tx(
                        tx,
                        "board.task_settled",
                        &task,
                        &serde_json::json!({"state":"cancelled","error":"goal_covered"}),
                        command.at,
                    )?;
                    retired += 1;
                }
            }
            let result = serde_json::json!({
                "converged": true,
                "reason": command.reason,
                "retired": retired,
                "finish_active_work": true,
            });
            signal_tx(
                tx,
                command.root,
                command.run,
                "converging",
                &result,
                command.at,
            )?;
            crate::repositories::board_transitions::receipt(
                tx,
                command.scope,
                command.key,
                command.fingerprint,
                result,
            )
        })
    }

    pub fn workshop_assess_command(&self, command: WorkshopAssessCommand<'_>) -> PResult<Value> {
        self.immediate_transaction(|tx| {
            if let Some(value) = crate::repositories::board_transitions::replay(
                tx,
                command.scope,
                command.key,
                command.fingerprint,
            )? {
                return Ok(value);
            }
            let scope = crate::repositories::board::scope(tx, command.run)?
                .ok_or_else(|| crate::fault(403, "board_claim_required"))?;
            if scope.state != "running" || scope.cancelled {
                return Err(crate::fault(403, "board_run_not_active"));
            }
            let claimed = scope
                .claimed
                .as_deref()
                .ok_or_else(|| crate::fault(409, "board_claim_required"))?;
            if claimed != command.root {
                return Err(crate::fault(409, "coverage_goal_owner_required"));
            }
            if !task_owned(tx, claimed, command.run)? {
                return Err(crate::fault(409, "swarm_requires_active_collaboration"));
            }
            if scope.root != command.root
                || cycle(tx, command.root)? != command.cycle
                || !recruitment_open(tx, command.root, command.cycle)?
            {
                return Err(crate::fault(409, "swarm_closed_or_split"));
            }
            let mut recruited = Vec::new();
            for area in &command.areas {
                if !crate::repositories::coverage::upsert_coverage(
                    tx,
                    command.root,
                    command.cycle,
                    &area.key,
                    &area.objective,
                    &area.status,
                    &area.evidence,
                )? {
                    return Err(crate::fault(409, "coverage_objective_changed"));
                }
                if area.status == "delegate" {
                    recruited.push(open_assess_opportunity(tx, &command, area)?);
                }
            }
            let rows = crate::repositories::coverage::view_rows(tx, command.root, command.cycle)?;
            if rows.len() > command.max_children {
                return Err(crate::fault(409, "coverage_capacity_exhausted"));
            }
            let mut supported = 0;
            let mut limited = 0;
            let mut unresolved = Vec::new();
            let areas = rows
                .iter()
                .map(|(key, objective, status, evidence)| {
                    match status.as_str() {
                        "supported" => supported += 1,
                        "limited" => limited += 1,
                        _ => unresolved.push(key.clone()),
                    }
                    serde_json::json!({
                        "key":key,
                        "objective":objective,
                        "status":status,
                        "evidence":evidence,
                    })
                })
                .collect::<Vec<_>>();
            let coverage = serde_json::json!({
                "supported": supported,
                "limited": limited,
                "unresolved": unresolved,
                "areas": areas,
            });
            let changes = command
                .areas
                .iter()
                .take(8)
                .map(|area| serde_json::json!({"key":area.key,"status":area.status}))
                .collect::<Vec<_>>();
            signal_tx(
                tx,
                command.root,
                command.run,
                "coverage",
                &serde_json::json!({
                    "changes": changes,
                    "more": command.areas.len() > 8,
                    "reason": command.reason,
                    "supported": coverage["supported"],
                    "limited": coverage["limited"],
                    "remaining": coverage["unresolved"].as_array().map_or(0, Vec::len),
                }),
                command.at,
            )?;
            let mut response = serde_json::json!({
                "coverage": compact_coverage(coverage),
                "recruited": recruited,
            });
            if response["coverage"]["unresolved"].as_array().is_some_and(|items| !items.is_empty())
                && command.collaboration_allowed
                && !opportunities_active(tx, command.root, command.cycle)?
                && command.budget["estimated_child_capacity"].as_i64().unwrap_or_default() != 0
                && command.budget["remaining_energy"].as_i64().unwrap_or_default() > 0
            {
                response["parallel_review"] = serde_json::json!({
                    "budget": command.budget,
                    "decision": "Independent read-only checks can attract peers. To request help, use recruit with gap_key and command_key if the expected gain justifies the cost. Keep coupled work local."
                });
            }
            crate::repositories::board_transitions::receipt(
                tx,
                command.scope,
                command.key,
                command.fingerprint,
                response,
            )
        })
    }

    pub fn board_progress_command(&self, command: BoardProgressCommand<'_>) -> PResult<Value> {
        self.immediate_transaction(|tx| {
            if let Some(value) = crate::repositories::board_transitions::replay(
                tx,
                command.scope,
                command.key,
                command.fingerprint,
            )? {
                return Ok(value);
            }
            let scope = crate::repositories::board::scope(tx, command.run)?
                .ok_or_else(|| crate::fault(403, "board_run_not_authorized"))?;
            if scope.state != "running" || scope.cancelled {
                return Err(crate::fault(403, "board_run_not_active"));
            }
            let claimed = scope
                .claimed
                .as_deref()
                .ok_or_else(|| crate::fault(409, "board_claim_required"))?;
            let task = crate::repositories::board::task_base(tx, claimed)?
                .ok_or_else(|| crate::fault(404, "board_task_not_found"))?;
            if task["state"] != "running" || task["run_id"] != command.run {
                return Err(crate::fault(409, "board_claim_not_owned"));
            }
            let mut progress = serde_json::json!({
                "run_id": command.run,
                "message": command.message,
                "updated_at": command.at,
            });
            crate::repositories::board::update_progress(
                tx,
                claimed,
                command.run,
                command.message,
                command.at,
            )?;
            crate::repositories::events::append_tx(
                tx,
                "board.progress_updated",
                claimed,
                &progress,
                command.at,
            )?;
            let root = scope.root;
            let workshop =
                task["parent_id"].is_string() || goal_view(tx, &root)?["mode"] == "swarm";
            if workshop {
                signal_tx(
                    tx,
                    &root,
                    command.run,
                    "progress",
                    &serde_json::json!({
                        "task_id":claimed,
                        "excerpt":command.message.chars().take(300).collect::<String>(),
                    }),
                    command.at,
                )?;
            }
            if let Some(parent) = task["parent_id"].as_str() {
                relay_progress_tx(
                    tx,
                    parent,
                    claimed,
                    command.message,
                    command.max_progress_bytes,
                    command.at,
                )?;
                let peers = crate::repositories::board::completed_child_summaries(tx, parent)?
                    .into_iter()
                    .map(|(task_id, title, excerpt)| {
                        serde_json::json!({"task_id":task_id,"title":title,"excerpt":excerpt})
                    })
                    .collect::<Vec<_>>();
                if !peers.is_empty() {
                    progress["untrusted_peer_results"] = serde_json::json!(peers);
                }
            }
            crate::repositories::board_transitions::receipt(
                tx,
                command.scope,
                command.key,
                command.fingerprint,
                progress,
            )
        })
    }

    pub fn workshop_assist_command(&self, command: WorkshopAssistCommand<'_>) -> PResult<Value> {
        self.immediate_transaction(|tx| {
            if let Some(value) = crate::repositories::board_transitions::replay(
                tx,
                command.scope,
                command.key,
                command.fingerprint,
            )? {
                return Ok(value);
            }
            let scope = crate::repositories::board::scope(tx, command.run)?
                .ok_or_else(|| crate::fault(403, "board_claim_required"))?;
            if scope.state != "running" || scope.cancelled {
                return Err(crate::fault(403, "board_run_not_active"));
            }
            let claimed = scope
                .claimed
                .as_deref()
                .ok_or_else(|| crate::fault(409, "board_claim_required"))?;
            if !task_owned(tx, claimed, command.run)? {
                return Err(crate::fault(409, "swarm_requires_active_collaboration"));
            }
            let start = cycle(tx, &scope.root)?;
            if !recruitment_open(tx, &scope.root, start)? {
                return Err(crate::fault(409, "swarm_closed_or_split"));
            }
            let gap = command.gap.trim().to_lowercase();
            if gap.is_empty() || gap.len() > ant3_plugin_api::identity::IDENTIFIER_BYTES {
                return Err(crate::fault(400, "invalid_gap_key"));
            }
            let response = match command.kind {
                "offer" => {
                    let title = command.title.unwrap_or_default().trim();
                    if title.is_empty() || title.len() > command.max_title_bytes {
                        return Err(crate::fault(400, "invalid_assist_title"));
                    }
                    let areas = crate::repositories::coverage::view_rows(tx, &scope.root, start)?;
                    if areas.len() >= command.max_areas
                        || areas.iter().any(|(key, _, _, _)| key == &gap)
                    {
                        return Err(crate::fault(409, "assist_requires_new_gap"));
                    }
                    crate::repositories::coverage::offer_assist(
                        tx,
                        &scope.root,
                        start,
                        &gap,
                        title,
                        command.run,
                    )?;
                    let data = serde_json::json!({"key":gap,"objective":title,"read_only":true});
                    signal_tx(tx, &scope.root, command.run, "offered", &data, command.at)?;
                    data
                }
                "take" | "release" => {
                    let release = command.kind == "release";
                    let assigned = if release {
                        None
                    } else {
                        tx.query_row(
                            "SELECT task_id FROM board_opportunities WHERE root_id=? AND cycle=? AND gap_key=?",
                            params![scope.root, start, gap],
                            |row| row.get::<_, String>(0),
                        ).optional()?
                    };
                    if let Some(task_id) = assigned {
                        json!({"gap_key":gap,"status":"already_assigned","task_id":task_id})
                    } else if crate::repositories::coverage::take_assist(
                        tx,
                        &scope.root,
                        start,
                        &gap,
                        command.run,
                        release,
                    )? == 0
                    {
                        if !release
                            && crate::repositories::demand::probe_objective(
                                tx, &scope.root, start, &gap, command.run,
                            )?.is_some()
                        {
                            json!({"gap_key":gap,"status":"research_proposal","next_action":"recruit"})
                        } else {
                            return Err(crate::fault(409, "assist_not_available"));
                        }
                    } else {
                        let data = json!({"key":gap,"read_only":true,"claimed":!release});
                        signal_tx(
                            tx,
                            &scope.root,
                            command.run,
                            if release { "released" } else { "taken" },
                            &data,
                            command.at,
                        )?;
                        data
                    }
                }
                _ => return Err(crate::fault(400, "unknown_workshop_assist_action")),
            };
            crate::repositories::board_transitions::receipt(
                tx,
                command.scope,
                command.key,
                command.fingerprint,
                response,
            )
        })
    }
}

fn reopen_signal(
    tx: &Transaction<'_>,
    root: &str,
    run: &str,
    key: Option<&str>,
    reason: &str,
    at: i64,
) -> PResult<()> {
    let start = cycle(tx, root)?;
    let gap = match key {
        Some(key) => {
            let key = key.trim().to_lowercase();
            if key.is_empty() || key.len() > ant3_plugin_api::identity::IDENTIFIER_BYTES {
                return Err(crate::fault(400, "invalid_gap_key"));
            }
            key
        }
        None => crate::repositories::coverage::own_opportunity(tx, root, start, run)?
            .unwrap_or_default(),
    };
    if gap.is_empty() {
        return Ok(());
    }
    let changed = crate::repositories::coverage::reopen(tx, root, start, &gap, reason)?;
    if changed != 0 {
        signal_tx(
            tx,
            root,
            run,
            "reopened",
            &json!({"key":gap,"reopened":true,"reason":reason}),
            at,
        )?;
    }
    Ok(())
}

impl crate::Database {
    pub fn workshop_signal(
        &self,
        root: &str,
        run: &str,
        kind: &str,
        data: &Value,
        at: i64,
    ) -> PResult<()> {
        self.immediate_transaction(|tx| signal_tx(tx, root, run, kind, data, at))
    }
}

pub struct WorkshopChangeData {
    pub cursor: i64,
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
                if changes.len() == 8 || (body.len() > remaining && !changes.is_empty()) {
                    truncated = true;
                    break;
                }
                cursor = seq;
                if body.len() > remaining {
                    truncated = true;
                    break;
                }
                remaining -= body.len();
                changes.push(body);
            }
            if cursor == after {
                return Ok(None);
            }
            let coverage = crate::repositories::coverage::view_rows(tx, &root, cycle)?;
            let gaps = gaps(tx, &root, cycle)?;
            let assists = crate::repositories::coverage::assist_rows(tx, &root, cycle)?;
            Ok(Some(WorkshopChangeData {
                root,
                cycle,
                changes,
                cursor,
                truncated,
                coverage,
                gaps,
                assists,
            }))
        })
    }
}
