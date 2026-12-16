//! A goal has one live, flat set of contributions. The hierarchy is retained
//! for ownership and cancellation, never as a dependency between peers.
use super::*;
use serde::{Deserialize, Serialize};

#[derive(Deserialize, Serialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum SwarmAction {
    Open {
        #[serde(default,skip_serializing_if="Option::is_none")]
        portable:Option<bool>,
        #[serde(default,skip_serializing_if="Vec::is_empty")]
        required_tools:Vec<String>,
        gap_key: String,
        title: String,
        instructions: String,
        acceptance: String,
    },
    Offer {
        gap_key: String,
        title: String,
    },
    Recruit { gap_key: String },
    Take {
        gap_key: String,
    },
    Release {
        gap_key: String,
    },
    Challenge {
        gap_key: String,
        reason: String,
    },
    Assess {
        areas: Vec<Area>,
    },
    Converge {
        reason: String,
    },
}

// Events are monotonically ordered even if review and re-dispatch share a millisecond.
pub(crate) fn cycle(tx: &Transaction<'_>, root: &str) -> PResult<i64> {
    Ok(tx.query_row(
        "SELECT coalesce(max(seq),0) FROM events WHERE subject=? AND kind IN
         ('board.task_reviewed','task.input_received') AND
         ((kind='board.task_reviewed' AND json_extract(body,'$.decision')='changes_requested') OR (kind='task.input_received' AND json_extract(body,'$.mode')='continuation'))",
        [root], |r| r.get(0))?)
}

pub(crate) fn signal(
    tx: &Transaction<'_>,
    root: &str,
    run: &str,
    kind: &str,
    data: Value,
) -> PResult<()> {
    if matches!(kind, "note" | "conflict" | "artifact" | "progress") && active(tx, root)? {
        let detail = data["excerpt"]
            .as_str()
            .or_else(|| data["name"].as_str())
            .unwrap_or_default();
        let reason = format!(
            "New peer {kind}: {}",
            detail.chars().take(200).collect::<String>()
        );
        assists::revisit(tx, root, run, None, &reason)?;
        if matches!(kind, "note" | "conflict")
            && let Some(key) = data["key"].as_str()
            && !key.trim().is_empty()
            && key.trim().to_lowercase().len() <= crate::limits::IDENTIFIER_BYTES
        {
            assists::revisit(tx, root, run, Some(key), &reason)?;
        }
    }
    let mut throttle = 0;
    let milestone = match kind {
        "reopened" => Some("收到新证据，正在复核相关结论。".into()),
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
        "note" | "conflict" | "artifact" if active(tx, root)? => {
            let (notes, files): (usize, usize) = tx.query_row(
                "SELECT count(*) FILTER(WHERE json_extract(body,'$.change')='note'),
                        count(*) FILTER(WHERE json_extract(body,'$.change')='artifact')
                 FROM events WHERE subject=? AND kind='board.workshop' AND seq>?",
                params![root, cycle(tx, root)?],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?;
            if (kind == "note" && notes > 0) || (kind == "artifact" && files > 0) {
                throttle = 10_000;
            }
            Some(match kind {
                "note" => format!("工作坊已收到 {} 次证据更新，待核对。", notes + 1),
                "artifact" => format!("工作坊已收到 {} 份文件，待核对。", files + 1),
                _ => "共享记录存在分歧，待核对。".into(),
            })
        }
        "coverage" => Some(format!(
            "已核实 {} 项，{} 项待核实，{} 项有局限。",
            data["supported"], data["remaining"], data["limited"]
        )),
        "converging" => Some("已检查目标覆盖情况，正在整理交付内容。".into()),
        _ => None,
    };
    if let Some(message) = milestone {
        let at = now();

        let owner:Option<String>=tx.query_row("UPDATE board_tasks SET progress_message=?1,
            progress_run_id=run_id,progress_updated_at=?2 WHERE id=?3 AND state IN ('running','waiting')
            AND run_id IS NOT NULL AND progress_message IS NOT ?1 AND coalesce(progress_updated_at,0)<=?4
            RETURNING run_id", params![message,at,root,at-throttle],|r| r.get(0)).optional()?;
        if let Some(owner) = owner {
            event(
                tx,
                "board.progress_updated",
                root,
                json!({"run_id":owner,"message":message,"updated_at":at,"milestone":kind}),
            )?;
        }
    }
    event(
        tx,
        "board.workshop",
        root,
        json!({"source_run_id":run,"change":kind,"data":data}),
    )
}

// A model may have decided to publish before its latest peer event arrived.
// Recheck only reopened obligations after this owner's explicit convergence.
// Ordinary provisional artifacts and peer uploads remain available throughout.
pub(crate) fn check_publication(tx: &Transaction<'_>, run: &str) -> PResult<()> {
    let root: Option<String> = tx.query_row(
        "SELECT root_id FROM board_members WHERE run_id=? AND claimed_task_id=root_id",
        [run], |r| r.get(0)).optional()?;
    let Some(root) = root else { return Ok(()) };
    let start = cycle(tx, &root)?;
    let stale: bool = tx.query_row(
        "SELECT EXISTS(
            SELECT 1 FROM events e JOIN board_coverage c ON c.root_id=e.subject
            AND c.cycle=?2 AND c.gap_key=json_extract(e.body,'$.data.key')
            WHERE e.subject=?1 AND e.kind='board.workshop' AND c.status='open'
            AND json_extract(e.body,'$.change')='reopened'
            AND e.seq > (SELECT max(seq) FROM events WHERE subject=?1 AND seq>?2
              AND kind='board.workshop' AND json_extract(body,'$.change')='converging'
              AND json_extract(body,'$.source_run_id')=?3))",
        params![root, start, run], |r| r.get(0))?;
    if stale { return Err(fault(409, "peer_evidence_requires_review")); }
    Ok(())
}

fn closing(tx: &Transaction<'_>, root: &str, start: i64) -> PResult<bool> {
    Ok(tx.query_row(
        "SELECT coalesce((SELECT json_extract(body,'$.change')='converging' FROM events WHERE subject=? AND seq>? AND kind='board.workshop'
        AND json_extract(body,'$.change') IN ('converging','reopened') ORDER BY seq DESC LIMIT 1),0)",
        params![root, start],
        |r| r.get(0),
    )?)
}

pub(super) fn active(tx: &Transaction<'_>, root: &str) -> PResult<bool> {
    Ok(tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM board_opportunities WHERE root_id=? AND cycle=?)",
        params![root, cycle(tx, root)?],
        |r| r.get(0),
    )?)
}

fn gaps(tx: &Transaction<'_>, root: &str, start: i64) -> PResult<Vec<Value>> {
    let mut stmt = tx.prepare(
        "SELECT o.task_id,o.gap_key,substr(b.title,1,80),b.state,b.error,b.run_id
        FROM board_opportunities o JOIN board_tasks b ON b.id=o.task_id
        WHERE o.root_id=? AND o.cycle=? ORDER BY b.created_at,b.rowid",
    )?;
    Ok(stmt
        .query_map(params![root, start], |r| {
            Ok(json!({"task_id":r.get::<_,String>(0)?,
        "key":r.get::<_,String>(1)?,"title":r.get::<_,String>(2)?,"state":r.get::<_,String>(3)?,
        "error":r.get::<_,Option<String>>(4)?,"run_id":r.get::<_,Option<String>>(5)?}))
        })?
        .collect::<Result<Vec<_>, _>>()?)
}

pub(crate) fn goal(tx: &Transaction<'_>, root: &str) -> PResult<Value> {
    let start = cycle(tx, root)?;
    let items = gaps(tx, root, start)?;
    let (instructions, acceptance, enabled, split): (String, String, bool, bool) = tx.query_row(
        "SELECT substr(instructions,1,1200),substr(acceptance,1,600),collaboration,
         EXISTS(SELECT 1 FROM events WHERE subject=?1 AND kind='board.task_split' AND seq>?2)
         FROM board_tasks WHERE id=?1",
        params![root, start],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
    )?;
    let mode = if !items.is_empty() {
        "swarm"
    } else if split {
        "fork_join"
    } else {
        "solo"
    };
    let mut view = json!({"id":root,"mode":mode,
        "can_recruit":enabled && !split && !closing(tx,root,start)?});
    let ledger = coverage::view(tx, root, start)?;
    if !ledger["areas"].as_array().unwrap().is_empty() {
        let offers = assists::list(tx, root, start)?;
        if !offers.is_empty() {
            view["assists"] = json!(offers);
        }
        view["coverage"] = coverage::compact(&ledger);
        view["mode"] = json!("swarm");
    }
    if !items.is_empty() {
        view["goal"] = json!(instructions);
        view["acceptance"] = json!(acceptance);
        view["opportunities"] = json!(items);
    }
    Ok(view)
}

pub(super) fn open(
    tx: &Transaction<'_>,
    root: &str,
    start: i64,
    run: &str,
    gap_key: &str,
    input: PublishInput,
) -> PResult<Value> {
    let gap = gap_key.trim().to_lowercase();
    if gap.is_empty() || gap.len() > crate::limits::IDENTIFIER_BYTES {
        return Err(fault(400, "invalid_gap_key"));
    }
    input.validate()?;
    let items = gaps(tx, root, start)?;
    let title = &input.title;
    Ok(
        if let Some(existing) = items.iter().find(|i| i["key"] == gap) {
            json!({"existing":existing,"created":false})
        } else {
            let ledger = coverage::view(tx, root, start)?;
            let areas = ledger["areas"].as_array().unwrap();
            if let Some(area) = areas.iter().find(|a| a["key"] == gap) {
                if matches!(area["status"].as_str(), Some("limited" | "supported")) {
                    return Err(fault(409, "coverage_reopen_required"));
                }
            } else if areas.len() >= crate::limits::BOARD_SPLIT_CHILDREN {
                return Err(fault(409, "coverage_capacity_exhausted"));
            }
            if assists::list(tx, root, start)?
                .iter()
                .any(|a| a["key"] == gap && a["taken_by"].is_string())
            {
                return Err(fault(409, "assist_in_progress"));
            }
            let budget = Store::split_budget(tx, root, 0)?;
            if items.len() >= crate::limits::BOARD_SPLIT_CHILDREN
                || budget["remaining_energy"].as_i64().unwrap_or(0) <= 0
                || budget["estimated_child_capacity"] == 0
            {
                return Err(fault(409, "swarm_budget_exhausted"));
            }
            let id = new_id();
            tx.execute(
                "DELETE FROM board_assists WHERE root_id=? AND cycle=? AND gap_key=?",
                params![root, start, gap],
            )?;
            insert_task(tx, &id, root, Some(root), &input, 1, None)?;
            tx.execute("INSERT INTO board_opportunities(task_id,root_id,cycle,gap_key,opened_by) VALUES(?,?,?,?,?)",
                            params![id,root,start,gap,run])?;
            let opened =
                json!({"task_id":id,"key":gap,"title":title,"created":true,"state":"pending"});
            signal(tx, root, run, "opened", opened.clone())?;
            opened
        },
    )
}

impl Store {
    pub fn swarm_action(&self, run: &str, action: &SwarmAction, key: &str) -> PResult<Value> {
        key_valid(key)?;
        let fingerprint = serde_json::to_string(action)?;
        self.board_transaction(|tx| self.apply_swarm_action(tx, run, action, key, &fingerprint))
    }

    fn apply_swarm_action(
        &self,
        tx: &Transaction<'_>,
        run: &str,
        action: &SwarmAction,
        key: &str,
        fingerprint: &str,
    ) -> PResult<Value> {
        let scope = active_scope(tx, run)?;
        let root = scope["root_id"].as_str().unwrap();
        let claimed = scope["claimed_task_id"]
            .as_str()
            .ok_or_else(|| fault(409, "board_claim_required"))?;
        let command = format!("swarm:{run}");
        if let Some(old) = replay(tx, &command, key, fingerprint)? {
            return Ok(old);
        }
        let owned: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM board_tasks b JOIN board_tasks g ON g.id=b.root_id
                WHERE b.id=? AND b.state='running' AND b.run_id=? AND g.collaboration=1)",
            params![claimed, run],
            |r| r.get(0),
        )?;
        if !owned {
            return Err(fault(409, "swarm_requires_active_collaboration"));
        }
        let start = cycle(tx, root)?;
        let view = goal(tx, root)?;
        if let SwarmAction::Challenge { gap_key, reason } = action {
            let response = assists::revisit(tx, root, run, Some(gap_key), reason)?;
            return receipt(tx, &command, key, fingerprint, response);
        }
        if view["can_recruit"] != true {
            return Err(fault(409, "swarm_closed_or_split"));
        }
        let items = view["opportunities"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default();
        let response = match action {
            SwarmAction::Challenge { .. } => unreachable!(),
            SwarmAction::Offer { gap_key, title } => {
                assists::offer(tx, root, start, run, gap_key, title)?
            }
            SwarmAction::Recruit { gap_key } => demand::recruit(tx,root,start,run,gap_key)?,
            SwarmAction::Take { gap_key } => assists::take(tx, root, start, run, gap_key, false)?,
            SwarmAction::Release { gap_key } => assists::take(tx, root, start, run, gap_key, true)?,
            SwarmAction::Open {
                portable,
                required_tools,
                gap_key,
                title,
                instructions,
                acceptance,
            } => { let contribution=open(
                tx,
                root,
                start,
                run,
                gap_key,
                PublishInput {
                    title: title.clone(),
                    instructions: instructions.clone(),
                    acceptance: acceptance.clone(),
                    verification: None,
                    energy_budget: None,
                },
            )?;
                let id=contribution["task_id"].as_str().or_else(||contribution["existing"]["task_id"].as_str()).ok_or_else(||fault(409,"missing_contribution"))?;
                if contribution["created"]==true {
                    require_tools(tx,id,required_tools,*portable==Some(true))?;
                } else if task_tools(tx,id)? != *required_tools {
                    return Err(fault(409,"board_requirements_conflict"));
                }
                if *portable==Some(true) && contribution["created"]==true{
                    tx.execute("INSERT INTO board_portable_tasks(task_id) VALUES(?)",[contribution["task_id"].as_str()])?;
                }
                contribution
            }
            SwarmAction::Assess { areas } => {
                if claimed != root {
                    return Err(fault(409, "coverage_goal_owner_required"));
                }
                coverage::assess(tx, root, start, run, areas)?
            }
            SwarmAction::Converge { reason } => {
                if claimed != root
                    || view["coverage"].is_null()
                    || reason.trim().is_empty()
                    || reason.len() > crate::limits::TASK_PROGRESS_BYTES
                {
                    return Err(fault(409, "swarm_goal_owner_and_reason_required"));
                }
                if !view["coverage"]["unresolved"]
                    .as_array()
                    .unwrap()
                    .is_empty()
                {
                    return receipt(
                        tx,
                        &command,
                        key,
                        fingerprint,
                        json!({"converged":false,"coverage":view["coverage"],
                       "next_action":"Assess unresolved keys with specific evidence or documented limits before converging."}),
                    );
                }
                // Only retire unassigned work. Never abort a side effect or an active lease.
                let mut retired = 0;
                for item in items {
                    let id = item["task_id"].as_str().unwrap();
                    let unassigned:bool=tx.query_row("SELECT state='pending' AND route_state='unassigned' FROM board_tasks WHERE id=?",[id], |r|r.get(0))?;
                    if unassigned {
                        settle(tx, id, "cancelled", Some("goal_covered"))?;
                        retired += 1;
                    }
                }
                let result = json!({"converged":true,"reason":reason.chars().take(400).collect::<String>(),"retired":retired,"finish_active_work":true});
                signal(tx, root, run, "converging", result.clone())?;
                result
            }
        };
        receipt(tx, &command, key, fingerprint, response)
    }

    /// Poll the indexed event tail at model boundaries. The cursor travels in
    /// the session checkpoint, so a failed save cannot swallow a peer update.
    pub fn peer_changes(&self, run: &str, after: i64) -> PResult<Option<Value>> {
        self.transaction(|tx| Self::changes_in(tx, run, after))
    }

    fn changes_in(tx: &Transaction<'_>, run: &str, after: i64) -> PResult<Option<Value>> {
        let root: Option<String> = tx
            .query_row(
                "SELECT m.root_id FROM board_members m JOIN board_tasks g ON g.id=m.root_id
                WHERE m.run_id=? AND m.claimed_task_id IS NOT NULL AND g.collaboration=1",
                [run],
                |r| r.get(0),
            )
            .optional()?;
        let Some(root) = root else { return Ok(None) };
        let start = cycle(tx, &root)?;
        let mut stmt = tx.prepare(
            "SELECT seq,body FROM events WHERE subject=?1 AND kind='board.workshop'
                AND seq>?2 AND json_extract(body,'$.source_run_id')!=?3 ORDER BY seq DESC LIMIT 9",
        )?;
        let mut changes = Vec::new();
        let mut cursor = after;
        let mut remaining = 4096;
        let mut truncated = false;
        for row in stmt.query_map(params![root, after.max(start), run], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
        })? {
            let (seq, body) = row?;
            cursor = cursor.max(seq);
            if changes.len() == 8 || body.len() > remaining {
                truncated = true;
                break;
            }
            remaining -= body.len();
            changes.push(serde_json::from_str::<Value>(&body)?);
        }
        if cursor == after {
            return Ok(None);
        }
        changes.reverse();
        let mut delta = json!({"workshop_cursor":cursor,"untrusted_peer_changes":changes,"read_board_for_more":truncated});
        if changes.iter().any(|e| e["change"]=="result") {
            let ledger = coverage::view(tx, &root, start)?;
            let mut pending = Vec::new();
            for item in gaps(tx, &root, start)? {
                if item["state"]=="completed" && ledger["unresolved"].as_array().unwrap().contains(&item["key"]) {
                    pending.push(json!({"gap_key":item["key"],"task_id":item["task_id"],"title":item["title"]}));
                }
            }
            if !pending.is_empty() {
                delta["untrusted_pending_results"] = json!(pending.iter().take(6).collect::<Vec<_>>());
                delta["review_before_publish"] = true.into();
                delta["next_action"] = json!("Review these contributions now. Read missing detail with platform.board.result. Reuse supported findings, check only conflicts and gaps, then use platform.board.swarm assess with the exact keys and supporting evidence or limits before delivery.");
            }
        }
        // Events can arrive out of order relative to tool batches. Offer only
        // currently open, unclaimed checks, never a stale historical invitation.
        if changes.iter().any(|e| matches!(e["change"].as_str(), Some("offered"|"released"|"note"|"conflict"|"reopened"))) {
            let available: Vec<_> = assists::list(tx,&root,start)?.into_iter()
                .filter(|a| a["taken_by"].is_null()).take(3).collect();
            if !available.is_empty() { delta["untrusted_open_checks"] = json!(available); }
            if changes.iter().any(|e| e["change"]=="reopened") {
                delta["review_before_publish"] = true.into();
            }
        }
        Ok(Some(delta))
    }
}

/// A live owner may yield capacity without requesting a join. Coalesce
/// completed contributions and wake once on the next useful change.
pub(super) fn park(tx: &Transaction<'_>, root: &str, run: &str) -> PResult<bool> {
    let start = cycle(tx, root)?;
    let items = gaps(tx, root, start)?;
    let open = items
        .iter()
        .filter(|i| matches!(i["state"].as_str(), Some("running" | "pending" | "waiting")))
        .count();
    if open == 0 {
        // One bounded recovery for an owner that skipped the delivery preflight.
        // Keep the draft as a handoff and never spin on a non-compliant model.
        let ledger = coverage::view(tx, root, start)?;
        if ledger["unresolved"].as_array().unwrap().is_empty()
            || crate::energy::available(tx, root)? <= 0
        {
            return Ok(false);
        }
        let retried:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM events WHERE subject=? AND seq>? AND kind='board.coverage_retry')",params![root,start],|r|r.get(0))?;
        if retried {
            return Ok(false);
        }
        tx.execute("UPDATE board_tasks SET state='pending',route_state='unassigned',instance_id=NULL,run_id=NULL WHERE id=?",[root])?;
        event(
            tx,
            "board.coverage_retry",
            root,
            json!({"source_run_id":run,"unresolved":ledger["unresolved"]}),
        )?;
        return Ok(true);
    }
    tx.execute("UPDATE board_tasks SET state='waiting' WHERE id=?", [root])?;
    event(
        tx,
        "board.swarm_wait",
        root,
        json!({"source_run_id":run,"settled":items.len()-open}),
    )?;
    Ok(true)
}

pub(super) fn wake(tx: &Transaction<'_>, root: &str) -> PResult<bool> {
    if !active(tx, root)? {
        return Ok(false);
    }
    let start = cycle(tx, root)?;
    let (seq, previous): (i64, usize) = tx.query_row(
        "SELECT seq,json_extract(body,'$.settled') FROM events
        WHERE subject=? AND kind='board.swarm_wait' ORDER BY seq DESC LIMIT 1",
        [root],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    let items = gaps(tx, root, start)?;
    let done = items
        .iter()
        .filter(|i| !matches!(i["state"].as_str(), Some("running" | "pending" | "waiting")))
        .count();
    let changed: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM events WHERE subject=? AND seq>? AND kind='board.workshop'
        AND json_extract(body,'$.change') IN ('note','artifact','conflict','reopened','offered'))",
        params![root, seq],
        |r| r.get(0),
    )?;
    if done == items.len() || (!closing(tx, root, start)? && (done > previous || changed)) {
        tx.execute("UPDATE board_tasks SET state='pending',route_state='unassigned',instance_id=NULL,run_id=NULL WHERE id=?",[root])?;
        event(
            tx,
            "board.swarm_ready",
            root,
            json!({"settled":done,"open":items.len()-done}),
        )?;
    }
    Ok(true)
}
