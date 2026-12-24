//! A goal has one live, flat set of contributions. The hierarchy is retained
//! for ownership and cancellation, never as a dependency between peers.
use super::*;

pub use crate::core_host::protocol::board::SwarmAction;
use crate::core_host::protocol::board::SwarmOpening;
use ant3_storage::repositories::board_workshop::{WorkshopOpenCommand, WorkshopOpening};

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
                    max_areas: crate::core_host::limits::BOARD_SPLIT_CHILDREN,
                    max_title_bytes: crate::core_host::limits::TASK_TITLE_BYTES,
                    at: now(),
                },
            );
        }
        if let SwarmAction::Recruit { gap_key } = action {
            return self.swarm_recruit(run, gap_key, key, &fingerprint);
        }
        if let SwarmAction::Challenge { gap_key, reason } = action {
            let gap = crate::core_host::workshop::swarm::gap_key(gap_key)?;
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
        match action {
            SwarmAction::Open {
                portable,
                required_tools,
                gap_key,
                title,
                instructions,
                acceptance,
            } => {
                let item = SwarmOpening {
                    gap_key: gap_key.clone(),
                    title: title.clone(),
                    instructions: instructions.clone(),
                    acceptance: acceptance.clone(),
                    required_tools: required_tools.clone(),
                    portable: *portable == Some(true),
                };
                return self.swarm_open(
                    run,
                    vec![(json!(gap_key), prepare_open(item))],
                    false,
                    key,
                    &fingerprint,
                );
            }
            SwarmAction::OpenBatch { tasks } => {
                if tasks.is_empty() || tasks.len() > crate::core_host::limits::BOARD_SPLIT_CHILDREN
                {
                    return Err(fault(400, "invalid_swarm_batch"));
                }
                let items = tasks
                    .iter()
                    .map(|raw| {
                        let item = serde_json::from_value(raw.clone())
                            .map_err(|_| fault(400, "invalid_swarm_open_item"))
                            .and_then(prepare_open);
                        (json!(raw["gap_key"].as_str()), item)
                    })
                    .collect();
                return self.swarm_open(run, items, true, key, &fingerprint);
            }
            _ => {}
        }
        if matches!(action, SwarmAction::Converge { .. }) {
            return self.swarm_converge(run, action, key, &fingerprint);
        }
        if matches!(action, SwarmAction::Assess { .. }) {
            return self.swarm_assess(run, action, key, &fingerprint);
        }
        unreachable!("all swarm actions use typed Storage commands")
    }

    fn swarm_open(
        &self,
        run: &str,
        items: Vec<(Value, PResult<WorkshopOpening>)>,
        batch: bool,
        key: &str,
        fingerprint: &str,
    ) -> PResult<Value> {
        let scope = self.database().active_board_scope(run)?;
        let root = scope["root_id"]
            .as_str()
            .ok_or_else(|| fault(403, "board_claim_required"))?;
        let cycle = self.database().workshop_cycle(root)?;
        let settings = self.settings_config()?;
        let (available, average, pending) = self.database().workshop_budget_inputs(root)?;
        let budget = crate::core_host::scheduling::board::split_budget(
            available,
            average,
            pending,
            0,
            settings.energy.unknown_cost,
        );
        let scope = format!("swarm:{run}");
        self.database().workshop_open_command(
            WorkshopOpenCommand {
                run,
                root,
                cycle,
                max_children: crate::core_host::limits::BOARD_SPLIT_CHILDREN,
                remaining_energy: budget["remaining_energy"].as_i64().unwrap_or_default(),
                estimated_child_capacity: budget["estimated_child_capacity"]
                    .as_i64()
                    .unwrap_or_default(),
                scope: &scope,
                key,
                fingerprint,
                at: now(),
            },
            items,
            batch,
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
        crate::core_host::workshop::swarm::validate_action(action, claimed == root, &view)?;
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

    fn swarm_assess(
        &self,
        run: &str,
        action: &SwarmAction,
        key: &str,
        fingerprint: &str,
    ) -> PResult<Value> {
        let SwarmAction::Assess { areas, reason } = action else {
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
        crate::core_host::workshop::swarm::validate_action(action, claimed == root, &view)?;
        let reason = reason.as_deref().map(str::trim).filter(|s| !s.is_empty());
        if reason.is_some_and(|s| s.len() > crate::core_host::limits::TASK_PROGRESS_BYTES) {
            return Err(fault(400, "invalid_swarm_assessment_reason"));
        }
        let normalized = crate::core_host::workshop::coverage::normalize(areas)?;
        let settings = self.settings_config()?;
        let (available, average, pending) = self.database().workshop_budget_inputs(root)?;
        let budget = crate::core_host::scheduling::board::split_budget(
            available,
            average,
            pending,
            0,
            settings.energy.unknown_cost,
        );
        let areas = normalized
            .into_iter()
            .map(
                |area| ant3_storage::repositories::board_workshop::WorkshopAssessArea {
                    key: area.key,
                    objective: area.objective.to_owned(),
                    status: match area.status {
                        crate::core_host::protocol::board::CoverageStatus::Open => "open",
                        crate::core_host::protocol::board::CoverageStatus::Delegate => "delegate",
                        crate::core_host::protocol::board::CoverageStatus::Supported => "supported",
                        crate::core_host::protocol::board::CoverageStatus::Limited => "limited",
                    }
                    .to_owned(),
                    evidence: area.evidence.to_owned(),
                },
            )
            .collect();
        let cycle = self.database().workshop_cycle(root)?;
        let scope = format!("swarm:{run}");
        self.database().workshop_assess_command(
            ant3_storage::repositories::board_workshop::WorkshopAssessCommand {
                run,
                root,
                cycle,
                areas,
                reason,
                budget,
                collaboration_allowed: demand::allowed(&settings),
                max_children: crate::core_host::limits::BOARD_SPLIT_CHILDREN,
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
        let budget = crate::core_host::scheduling::board::split_budget(
            context.available_energy,
            context.average_energy,
            context.pending_tasks,
            0,
            settings.energy.unknown_cost,
        );
        let ledger = crate::core_host::workshop::coverage::summary(context.areas.clone());
        let assists = context
            .assists
            .iter()
            .map(|(key, objective, taken_by)| {
                json!({"key":key,"objective":objective,"taken_by":taken_by})
            })
            .collect::<Vec<_>>();
        crate::core_host::workshop::swarm::open_allowed(
            &gap_key.trim().to_lowercase(),
            &ledger,
            &assists,
            context.opportunity_count,
            &budget,
        )?;
        crate::core_host::workshop::demand::validate_budget(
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
                    crate::core_host::algorithms::traces::effective_strength_with(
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
        let contribution = crate::core_host::workshop::demand::contribution(&area);
        let current = context
            .trace
            .map(|(raw, updated)| {
                crate::core_host::algorithms::traces::effective_strength_with(
                    raw,
                    updated,
                    now(),
                    settings.traces.half_life_ms(),
                )
            })
            .unwrap_or_default();
        let trace_strength = crate::core_host::algorithms::traces::reinforce_with(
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

    pub(crate) fn recruit_for_run(
        &self,
        run: &str,
        gap_key: &str,
        key: &str,
        fingerprint: &str,
    ) -> PResult<Value> {
        self.swarm_recruit(run, gap_key, key, fingerprint)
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
            let ledger = crate::core_host::workshop::coverage::summary(data.coverage);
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
                    "Review these contributions now. Read missing detail with core.board.result. Reuse supported findings, check only conflicts and gaps, then use core.swarm.manage assess with the exact keys and supporting evidence or limits before delivery."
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

fn prepare_open(item: SwarmOpening) -> PResult<WorkshopOpening> {
    let gap = crate::core_host::workshop::swarm::gap_key(&item.gap_key)?;
    validate_required_tools(&item.required_tools, item.portable)?;
    let publication = crate::core_host::workshop::swarm::contribution(
        &item.title,
        &item.instructions,
        &item.acceptance,
    );
    publication.validate()?;
    Ok(WorkshopOpening {
        gap,
        title: publication.title,
        instructions: publication.instructions,
        acceptance: publication.acceptance,
        required_tools: item.required_tools,
        portable: item.portable,
    })
}
