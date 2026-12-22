//! A goal has one live, flat set of contributions. The hierarchy is retained
//! for ownership and cancellation, never as a dependency between peers.
use super::*;
use ant3_core::workshop::swarm;

pub use ant3_core::protocol::board::SwarmAction;

// Events are monotonically ordered even if review and re-dispatch share a millisecond.
pub(crate) fn cycle(tx: &Transaction<'_>, root: &str) -> PResult<i64> {
    ant3_storage::repositories::board_workshop::cycle(tx, root)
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
            && key.trim().to_lowercase().len() <= ant3_plugin_api::identity::IDENTIFIER_BYTES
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
            let (notes, files) = ant3_storage::repositories::board_workshop::change_counts(
                tx,
                root,
                cycle(tx, root)?,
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

        let owner = ant3_storage::repositories::board_workshop::relay_progress(
            tx,
            &message,
            root,
            at,
            at - throttle,
        )?;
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

fn closing(tx: &Transaction<'_>, root: &str, start: i64) -> PResult<bool> {
    ant3_storage::repositories::board_workshop::closing(tx, root, start)
}

pub(super) fn active(tx: &Transaction<'_>, root: &str) -> PResult<bool> {
    ant3_storage::repositories::board_workshop::opportunities_active(tx, root, cycle(tx, root)?)
}

fn gaps(tx: &Transaction<'_>, root: &str, start: i64) -> PResult<Vec<Value>> {
    Ok(ant3_storage::repositories::board_workshop::gaps(tx, root, start)?.into_iter().map(|(task_id,key,title,state,error,run_id)| json!({"task_id":task_id,"key":key,"title":title,"state":state,"error":error,"run_id":run_id})).collect())
}

pub(crate) fn goal(tx: &Transaction<'_>, root: &str) -> PResult<Value> {
    let start = cycle(tx, root)?;
    let items = gaps(tx, root, start)?;
    let (instructions, acceptance, enabled, split) =
        ant3_storage::repositories::board_workshop::root_details(tx, root, start)?;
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
    let gap = swarm::gap_key(gap_key)?;
    input.validate()?;
    let items = gaps(tx, root, start)?;
    let title = &input.title;
    Ok(
        if let Some(existing) = items.iter().find(|i| i["key"] == gap) {
            json!({"existing":existing,"created":false})
        } else {
            let ledger = coverage::view(tx, root, start)?;
            let offers = assists::list(tx, root, start)?;
            let budget = Store::split_budget(tx, root, 0)?;
            swarm::open_allowed(&gap, &ledger, &offers, items.len(), &budget)?;
            let id = new_id();
            ant3_storage::repositories::board_workshop::delete_assist(tx, root, start, &gap)?;
            insert_task(tx, &id, root, Some(root), &input, 1, None)?;
            ant3_storage::repositories::board_workshop::insert_opportunity(
                tx, &id, root, start, &gap, run,
            )?;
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
        let assist = match action {
            SwarmAction::Offer { gap_key, title } => {
                Some(("offer", gap_key.as_str(), Some(title.as_str())))
            }
            SwarmAction::Take { gap_key } => Some(("take", gap_key.as_str(), None)),
            SwarmAction::Release { gap_key } => Some(("release", gap_key.as_str(), None)),
            _ => None,
        };
        if let Some((kind, gap, title)) = assist {
            let scope = format!("swarm:{run}");
            return self.database().workshop_assist_command(
                ant3_storage::repositories::board_workshop::WorkshopAssistCommand {
                    run,
                    kind,
                    gap,
                    title,
                    scope: &scope,
                    key,
                    fingerprint: &fingerprint,
                    max_areas: ant3_core::limits::BOARD_SPLIT_CHILDREN,
                    max_title_bytes: ant3_core::limits::TASK_TITLE_BYTES,
                    at: now(),
                },
            );
        }
        if let SwarmAction::Recruit { gap_key } = action {
            return self.swarm_recruit(run, gap_key, key, &fingerprint);
        }
        if let SwarmAction::Challenge { gap_key, reason } = action {
            let gap = ant3_core::workshop::swarm::gap_key(gap_key)?;
            let scope = format!("swarm:{run}");
            return self.database().workshop_challenge_command(
                ant3_storage::repositories::board_workshop::WorkshopChallengeCommand {
                    run,
                    gap: &gap,
                    reason: reason.trim(),
                    scope: &scope,
                    key,
                    fingerprint: &fingerprint,
                    at: now(),
                },
            );
        }
        if matches!(action, SwarmAction::Open { .. }) {
            return self.swarm_open(run, action, key, &fingerprint);
        }
        if matches!(action, SwarmAction::Converge { .. }) {
            return self.swarm_converge(run, action, key, &fingerprint);
        }
        self.board_transaction(|tx| self.apply_swarm_action(tx, run, action, key, &fingerprint))
    }

    fn swarm_open(
        &self,
        run: &str,
        action: &SwarmAction,
        key: &str,
        fingerprint: &str,
    ) -> PResult<Value> {
        let SwarmAction::Open {
            portable,
            required_tools,
            gap_key,
            title,
            instructions,
            acceptance,
        } = action
        else {
            unreachable!()
        };
        let scope = self.database().active_board_scope(run)?;
        let root = scope["root_id"]
            .as_str()
            .ok_or_else(|| fault(403, "board_claim_required"))?;
        let cycle = self.database().workshop_cycle(root)?;
        let view = self.database().workshop_goal(root)?;
        let claimed = scope["claimed_task_id"]
            .as_str()
            .ok_or_else(|| fault(409, "board_claim_required"))?;
        ant3_core::workshop::swarm::validate_action(action, claimed == root, &view)?;
        let settings = self.settings_config()?;
        let (available, average, pending) = self.database().workshop_budget_inputs(root)?;
        let budget = ant3_core::scheduling::board::split_budget(
            available,
            average,
            pending,
            0,
            settings.energy.unknown_cost,
        );
        let gap = ant3_core::workshop::swarm::gap_key(gap_key)?;
        let ledger = view
            .get("coverage")
            .cloned()
            .unwrap_or_else(|| json!({"supported":0,"limited":0,"unresolved":[],"areas":[]}));
        ant3_core::workshop::swarm::open_allowed(
            &gap,
            &ledger,
            view["assists"]
                .as_array()
                .map(Vec::as_slice)
                .unwrap_or_default(),
            view["opportunities"].as_array().map_or(0, Vec::len),
            &budget,
        )?;
        validate_required_tools(required_tools, *portable == Some(true))?;
        let publication = ant3_core::workshop::swarm::contribution(title, instructions, acceptance);
        publication.validate()?;
        let scope = format!("swarm:{run}");
        self.database().workshop_open_command(
            ant3_storage::repositories::board_workshop::WorkshopOpenCommand {
                run,
                root,
                cycle,
                gap: &gap,
                title: &publication.title,
                instructions: &publication.instructions,
                acceptance: &publication.acceptance,
                required_tools,
                portable: *portable == Some(true),
                max_children: ant3_core::limits::BOARD_SPLIT_CHILDREN,
                remaining_energy: budget["remaining_energy"].as_i64().unwrap_or_default(),
                estimated_child_capacity: budget["estimated_child_capacity"]
                    .as_i64()
                    .unwrap_or_default(),
                scope: &scope,
                key,
                fingerprint,
                at: now(),
            },
        )
    }

    fn swarm_converge(
        &self,
        run: &str,
        action: &SwarmAction,
        key: &str,
        fingerprint: &str,
    ) -> PResult<Value> {
        let SwarmAction::Converge { reason } = action else {
            unreachable!()
        };
        let scope = self.database().active_board_scope(run)?;
        let root = scope["root_id"]
            .as_str()
            .ok_or_else(|| fault(403, "board_claim_required"))?;
        let claimed = scope["claimed_task_id"]
            .as_str()
            .ok_or_else(|| fault(409, "board_claim_required"))?;
        let view = self.database().workshop_goal(root)?;
        ant3_core::workshop::swarm::validate_action(action, claimed == root, &view)?;
        if let Some(response) = ant3_core::workshop::swarm::unresolved_convergence(&view) {
            let scope = format!("swarm:{run}");
            return self
                .database()
                .workshop_receipt(&scope, key, fingerprint, response);
        }
        let cycle = self.database().workshop_cycle(root)?;
        let scope = format!("swarm:{run}");
        self.database().workshop_converge_command(
            ant3_storage::repositories::board_workshop::WorkshopConvergeCommand {
                run,
                root,
                cycle,
                reason,
                scope: &scope,
                key,
                fingerprint,
                at: now(),
            },
        )
    }

    fn swarm_recruit(
        &self,
        run: &str,
        gap_key: &str,
        key: &str,
        fingerprint: &str,
    ) -> PResult<Value> {
        let scope = self.database().active_board_scope(run)?;
        let root = scope["root_id"]
            .as_str()
            .ok_or_else(|| fault(403, "board_claim_required"))?;
        let cycle = self.database().workshop_cycle(root)?;
        let trail = demand::trail(cycle, gap_key);
        let context = self
            .database()
            .demand_recruit_context(run, gap_key, &trail)?;
        let settings = self.settings_config()?;
        if !demand::allowed(&settings) {
            return Err(fault(409, "collaboration_unavailable"));
        }
        let budget = ant3_core::scheduling::board::split_budget(
            context.available_energy,
            context.average_energy,
            context.pending_tasks,
            0,
            settings.energy.unknown_cost,
        );
        let ledger = ant3_core::workshop::coverage::summary(context.areas.clone());
        let assists = context
            .assists
            .iter()
            .map(|(key, objective, taken_by)| {
                json!({"key":key,"objective":objective,"taken_by":taken_by})
            })
            .collect::<Vec<_>>();
        ant3_core::workshop::swarm::open_allowed(
            &gap_key.trim().to_lowercase(),
            &ledger,
            &assists,
            context.opportunity_count,
            &budget,
        )?;
        ant3_core::workshop::demand::validate_budget(
            &settings.collaboration_preferences,
            context.crowd as i64,
            &budget,
            settings.energy.unknown_cost,
        )?;
        let gap = gap_key.trim().to_lowercase();
        let area = if ledger["areas"].as_array().is_some_and(Vec::is_empty) {
            let objective = context
                .probe_objective
                .as_ref()
                .ok_or_else(|| fault(409, "open_check_required"))?;
            let strength = context
                .trace
                .map(|(raw, updated)| {
                    ant3_core::algorithms::traces::effective_strength_with(
                        raw,
                        updated,
                        now(),
                        settings.traces.half_life_ms(),
                    )
                })
                .unwrap_or_default();
            if strength <= 0.0 || strength < settings.traces.perception_threshold {
                return Err(fault(409, "open_check_required"));
            }
            json!({"objective":objective})
        } else {
            ledger["areas"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|area| area["key"] == gap && area["status"] == "open")
                .cloned()
                .ok_or_else(|| fault(409, "open_check_required"))?
        };
        let contribution = ant3_core::workshop::demand::contribution(&area);
        let current = context
            .trace
            .map(|(raw, updated)| {
                ant3_core::algorithms::traces::effective_strength_with(
                    raw,
                    updated,
                    now(),
                    settings.traces.half_life_ms(),
                )
            })
            .unwrap_or_default();
        let trace_strength = ant3_core::algorithms::traces::reinforce_with(
            current,
            current,
            settings.traces.max_strength,
        );
        let scope = format!("swarm:{run}");
        self.database().workshop_recruit_command(
            ant3_storage::repositories::board_workshop::WorkshopRecruitCommand {
                run,
                root,
                cycle: context.cycle,
                gap: &gap,
                title: &contribution.title,
                instructions: &contribution.instructions,
                acceptance: &contribution.acceptance,
                probe_objective: context.probe_objective.as_deref(),
                trace_amount: current,
                trace_strength,
                scope: &scope,
                key,
                fingerprint,
                at: now(),
            },
        )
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
        let owned = ant3_storage::repositories::board_workshop::task_owned(tx, claimed, run)?;
        if !owned {
            return Err(fault(409, "swarm_requires_active_collaboration"));
        }
        let start = cycle(tx, root)?;
        let view = goal(tx, root)?;
        if let SwarmAction::Challenge { gap_key, reason } = action {
            let response = assists::revisit(tx, root, run, Some(gap_key), reason)?;
            return receipt(tx, &command, key, fingerprint, response);
        }
        swarm::validate_action(action, claimed == root, &view)?;
        let items = view["opportunities"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default();
        let response = match action {
            SwarmAction::Challenge { .. } => unreachable!(),
            SwarmAction::Offer { gap_key, title } => {
                assists::offer(tx, root, start, run, gap_key, title)?
            }
            SwarmAction::Recruit { gap_key } => demand::recruit(tx, root, start, run, gap_key)?,
            SwarmAction::Take { gap_key } => assists::take(tx, root, start, run, gap_key, false)?,
            SwarmAction::Release { gap_key } => assists::take(tx, root, start, run, gap_key, true)?,
            SwarmAction::Open {
                portable,
                required_tools,
                gap_key,
                title,
                instructions,
                acceptance,
            } => {
                let contribution = open(
                    tx,
                    root,
                    start,
                    run,
                    gap_key,
                    swarm::contribution(title, instructions, acceptance),
                )?;
                let id = contribution["task_id"]
                    .as_str()
                    .or_else(|| contribution["existing"]["task_id"].as_str())
                    .ok_or_else(|| fault(409, "missing_contribution"))?;
                if contribution["created"] == true {
                    require_tools(tx, id, required_tools, *portable == Some(true))?;
                } else if task_tools(tx, id)? != *required_tools {
                    return Err(fault(409, "board_requirements_conflict"));
                }
                if *portable == Some(true) && contribution["created"] == true {
                    ant3_storage::repositories::board_workshop::mark_portable(
                        tx,
                        contribution["task_id"].as_str().unwrap(),
                    )?;
                }
                contribution
            }
            SwarmAction::Assess { areas } => coverage::assess(tx, root, start, run, areas)?,
            SwarmAction::Converge { reason } => {
                if let Some(response) = swarm::unresolved_convergence(&view) {
                    return receipt(tx, &command, key, fingerprint, response);
                }
                // Only retire unassigned work. Never abort a side effect or an active lease.
                let mut retired = 0;
                for item in items {
                    let id = item["task_id"].as_str().unwrap();
                    let unassigned =
                        ant3_storage::repositories::board_workshop::pending_unassigned(tx, id)?;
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
        let Some(data) = self.database().workshop_change_data(run, after)? else {
            return Ok(None);
        };
        let changes = data
            .changes
            .into_iter()
            .map(|body| serde_json::from_str::<Value>(&body))
            .collect::<Result<Vec<_>, _>>()?;
        let cursor = after.max(data.cycle);
        let mut delta = json!({
            "workshop_cursor": cursor,
            "untrusted_peer_changes": changes,
            "read_board_for_more": data.truncated,
        });
        if delta["untrusted_peer_changes"]
            .as_array()
            .is_some_and(|items| items.iter().any(|item| item["change"] == "result"))
        {
            let ledger = ant3_core::workshop::coverage::summary(data.coverage);
            let mut pending = Vec::new();
            for (task_id, key, title, state, _, _) in data.gaps {
                if state == "completed"
                    && ledger["unresolved"]
                        .as_array()
                        .unwrap()
                        .contains(&json!(key))
                {
                    pending.push(json!({"gap_key":key,"task_id":task_id,"title":title}));
                }
            }
            if !pending.is_empty() {
                delta["untrusted_pending_results"] =
                    json!(pending.iter().take(6).collect::<Vec<_>>());
                delta["review_before_publish"] = true.into();
                delta["next_action"] = json!(
                    "Review these contributions now. Read missing detail with platform.board.result. Reuse supported findings, check only conflicts and gaps, then use platform.board.swarm assess with the exact keys and supporting evidence or limits before delivery."
                );
            }
        }
        if delta["untrusted_peer_changes"]
            .as_array()
            .is_some_and(|items| {
                items.iter().any(|item| {
                    matches!(
                        item["change"].as_str(),
                        Some("offered" | "released" | "note" | "conflict" | "reopened")
                    )
                })
            })
        {
            let available: Vec<_> = data
                .assists
                .into_iter()
                .filter(|(_, _, taken_by)| taken_by.is_none())
                .take(3)
                .map(|(key, objective, taken_by)| json!({"key":key,"objective":objective,"taken_by":taken_by}))
                .collect();
            if !available.is_empty() {
                delta["untrusted_open_checks"] = json!(available);
            }
            if delta["untrusted_peer_changes"]
                .as_array()
                .unwrap()
                .iter()
                .any(|item| item["change"] == "reopened")
            {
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
    let open = items.len() - swarm::settled_count(&items);
    if open == 0 {
        // One bounded recovery for an owner that skipped the delivery preflight.
        // Keep the draft as a handoff and never spin on a non-compliant model.
        let ledger = coverage::view(tx, root, start)?;
        let energy = crate::energy::available(tx, root)?;
        let retried =
            ant3_storage::repositories::board_transitions::coverage_retried(tx, root, start)?;
        if !swarm::should_retry_coverage(&ledger, energy, retried) {
            return Ok(false);
        }
        ant3_storage::repositories::board_transitions::resume_parent(tx, root)?;
        event(
            tx,
            "board.coverage_retry",
            root,
            json!({"source_run_id":run,"unresolved":ledger["unresolved"]}),
        )?;
        return Ok(true);
    }
    ant3_storage::repositories::board_transitions::park_parent(tx, root)?;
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
    let (seq, previous) = ant3_storage::repositories::board_workshop::swarm_wait(tx, root)?;
    let items = gaps(tx, root, start)?;
    let done = swarm::settled_count(&items);
    let changed = ant3_storage::repositories::board_workshop::workshop_changed(tx, root, seq)?;
    if swarm::should_wake(
        done,
        items.len(),
        previous,
        closing(tx, root, start)?,
        changed,
    ) {
        ant3_storage::repositories::board_transitions::resume_parent(tx, root)?;
        event(
            tx,
            "board.swarm_ready",
            root,
            json!({"settled":done,"open":items.len()-done}),
        )?;
    }
    Ok(true)
}
