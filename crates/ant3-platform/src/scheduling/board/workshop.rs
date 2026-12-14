//! A goal has one live, flat set of contributions. The hierarchy is retained
//! for ownership and cancellation, never as a dependency between peers.
use super::*;
use serde::{Deserialize, Serialize};

#[derive(Deserialize, Serialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum SwarmAction {
    Open {
        gap_key: String,
        title: String,
        instructions: String,
        acceptance: String,
    },
    Converge {
        reason: String,
    },
}

// Events are monotonically ordered even if review and re-dispatch share a millisecond.
pub(super) fn cycle(tx: &Transaction<'_>, root: &str) -> PResult<i64> {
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
    event(
        tx,
        "board.workshop",
        root,
        json!({"source_run_id":run,"change":kind,"data":data}),
    )
}

fn closing(tx: &Transaction<'_>, root: &str, start: i64) -> PResult<bool> {
    Ok(tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM events WHERE subject=? AND seq>? AND kind='board.workshop'
        AND json_extract(body,'$.change')='converging')",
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

pub(super) fn goal(tx: &Transaction<'_>, root: &str) -> PResult<Value> {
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
    if !items.is_empty() {
        view["goal"] = json!(instructions);
        view["acceptance"] = json!(acceptance);
        view["opportunities"] = json!(items);
    }
    Ok(view)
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
        if view["can_recruit"] != true {
            return Err(fault(409, "swarm_closed_or_split"));
        }
        let items = view["opportunities"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default();
        let response = match action {
            SwarmAction::Open {
                gap_key,
                title,
                instructions,
                acceptance,
            } => {
                let gap = gap_key.trim().to_lowercase();
                if gap.is_empty() || gap.len() > crate::limits::IDENTIFIER_BYTES {
                    return Err(fault(400, "invalid_gap_key"));
                }
                let input = PublishInput {
                    title: title.clone(),
                    instructions: instructions.clone(),
                    acceptance: acceptance.clone(),
                    verification: None,
                    energy_budget: None,
                };
                input.validate()?;
                if let Some(existing) = items.iter().find(|i| i["key"] == gap) {
                    json!({"existing":existing,"created":false})
                } else {
                    let budget = Self::split_budget(tx, root, 0)?;
                    if items.len() >= crate::limits::BOARD_SPLIT_CHILDREN
                        || budget["remaining_energy"].as_i64().unwrap_or(0) <= 0
                        || budget["estimated_child_capacity"] == 0
                    {
                        return Err(fault(409, "swarm_budget_exhausted"));
                    }
                    let id = new_id();
                    insert_task(tx, &id, root, Some(root), &input, 1, None)?;
                    tx.execute("INSERT INTO board_opportunities(task_id,root_id,cycle,gap_key,opened_by) VALUES(?,?,?,?,?)",
                            params![id,root,start,gap,run])?;
                    let opened = json!({"task_id":id,"key":gap,"title":title,"created":true,"state":"pending"});
                    signal(tx, root, run, "opened", opened.clone())?;
                    opened
                }
            }
            SwarmAction::Converge { reason } => {
                if claimed != root
                    || items.is_empty()
                    || reason.trim().is_empty()
                    || reason.len() > crate::limits::TASK_PROGRESS_BYTES
                {
                    return Err(fault(409, "swarm_goal_owner_and_reason_required"));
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
                let result = json!({"reason":reason.chars().take(400).collect::<String>(),"retired":retired,"finish_active_work":true});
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
        let mut stmt = tx.prepare(
            "SELECT seq,body FROM events WHERE subject=?1 AND kind='board.workshop'
                AND seq>?2 AND json_extract(body,'$.source_run_id')!=?3 ORDER BY seq DESC LIMIT 9",
        )?;
        let mut changes = Vec::new();
        let mut cursor = after;
        let mut remaining = 4096;
        let mut truncated = false;
        for row in stmt.query_map(params![root, after.max(cycle(tx, &root)?), run], |r| {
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
        Ok(Some(
            json!({"workshop_cursor":cursor,"untrusted_peer_changes":changes,"read_board_for_more":truncated}),
        ))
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
        return Ok(false);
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
        AND json_extract(body,'$.change') IN ('note','artifact','conflict'))",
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
