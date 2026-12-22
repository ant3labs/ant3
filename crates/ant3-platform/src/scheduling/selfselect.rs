//! Self-selection: idle peers claim work themselves; no central classifier.
//!
//! A wandering pool of ready instances (composition reproduced from verified
//! experience) scans open tasks. Each idle peer responds to a task with the
//! classic threshold probability against its own cost-adjusted threshold;
//! responding peers race to claim atomically. The control plane enforces
//! only physics: capacity, energy reservation, atomicity. Idle wandering
//! is unbilled. Presets with failures and no verified success can retire.
use crate::identity::new_id;
use crate::{
    settings::{SelfSelectSettings, Settings},
    store::{Store, event},
};
use ant3_core::roles::AntKind;
use ant3_storage::error::PResult;
use ant3_storage::now;
use rusqlite::Transaction;
use serde_json::{Value, json};
use std::collections::HashSet;

pub use ant3_core::algorithms::division::{pool_targets, responds};
use ant3_core::scheduling::selfselect::{Claim, Draw, accepts_check};

fn experience(tx: &Transaction<'_>) -> PResult<Vec<(String, u32, u32)>> {
    Ok(ant3_storage::repositories::experience::active_presets(tx)?
        .into_iter()
        .filter(|row| AntKind::takes_ordinary_work(&row.name, &row.version))
        .map(|row| (row.name, row.successes, row.failures))
        .collect())
}

// Keep the identity of each active ant on upgrade. A new execution instance
// may inherit a retired ant of the same preset, never its context or grants.
// The sweep holds the board write transaction throughout selection and insert.
fn bind_agents(tx: &Transaction<'_>) -> PResult<()> {
    let new = ant3_storage::repositories::selfselect::unbound_instances(tx)?;
    for (id, name, version) in new {
        let (agent, epoch) =
            ant3_storage::repositories::selfselect::reusable_agent(tx, &name, &version)?
                .unwrap_or_else(|| (id.clone(), 1));
        ant3_storage::repositories::selfselect::bind_instance(tx, &id, &agent, epoch)?;
    }
    Ok(())
}

/// Maintain the wandering pool toward reproduction targets. Returns the
/// number of standing idle instances after maintenance.
fn maintain_pool(tx: &Transaction<'_>, cfg: &SelfSelectSettings) -> PResult<usize> {
    let exp = experience(tx)?;
    let targets = ant3_core::algorithms::division::pool_targets_with_limit(
        &exp,
        cfg.pool_max as usize,
        cfg.poor_failures as u32,
    );
    // Retire idle instances of presets no longer targeted.
    let idle = ant3_storage::repositories::selfselect::idle_wandering(tx)?;
    for (agent, preset) in &idle {
        let target = targets
            .iter()
            .find(|(n, _)| n == preset)
            .map(|(_, n)| *n)
            .unwrap_or(0);
        let standing =
            ant3_storage::repositories::selfselect::standing_for_preset(tx, preset, false)?;
        if standing > target {
            ant3_storage::repositories::lifecycle::drain_tx(tx, agent, false, now())?;
            event(
                tx,
                "swarm.peer_retired",
                agent,
                json!({"preset_name":preset,"reason":"reproduction_target"}),
            )?;
        }
    }
    // Reproduce toward targets with fresh instances.
    for (preset, target) in &targets {
        let standing =
            ant3_storage::repositories::selfselect::standing_for_preset(tx, preset, true)?;
        if standing >= *target {
            continue;
        }
        let version = ant3_storage::repositories::selfselect::latest_preset_version(tx, preset)?;
        let Some(version) = version else { continue };
        let quota = crate::fleets::quota_used(tx)?;
        if quota >= crate::limits::INSTANCES {
            break;
        }
        ant3_storage::repositories::transactions::savepoint(tx, "wander_spawn")?;
        let result = crate::fleets::create_in(
            tx,
            &crate::fleets::FleetPlan {
                preset_name: preset.clone(),
                preset_version: version,
                count: 1,
                mode: "finite".into(),
                ttl_seconds: None,
                parameters: Default::default(),
            },
            &format!("wander-{}-{}", preset, uuid::Uuid::new_v4()),
        );
        match result {
            Ok(fleet) => {
                ant3_storage::repositories::transactions::release(tx, "wander_spawn")?;
                // Tag the fleet as wandering stock so maintenance can find it.
                ant3_storage::repositories::selfselect::set_fleet_wandering(
                    tx,
                    fleet["fleet_id"].as_str().unwrap(),
                )?;
                event(
                    tx,
                    "swarm.peer_spawned",
                    fleet["fleet_id"].as_str().unwrap(),
                    json!({"preset_name":preset,"target":target}),
                )?;
            }
            Err(_) => {
                ant3_storage::repositories::transactions::rollback_to(tx, "wander_spawn")?;
            }
        }
    }
    let standing = ant3_storage::repositories::selfselect::wandering_ready_count(tx)?;
    Ok(standing)
}

fn prepare_enabled(tx: &Transaction<'_>, on: bool, settings: &Settings) -> PResult<bool> {
    if !ant3_storage::repositories::plugin_state::enabled(tx)? {
        return Ok(false);
    }
    if !on {
        return Ok(true);
    }
    maintain_pool(tx, &settings.self_select)?;
    bind_agents(tx)?;
    Ok(true)
}

struct AssistanceClaimPlan {
    task: String,
    root: String,
    agent: String,
    preset: String,
    version: String,
    stimulus: f64,
    threshold: f64,
}

// Sample each peer once per signal revision. Repeated scheduler ticks do not
// increase a faint trail's probability of attracting help.
fn respond_to_checks(
    tx: &Transaction<'_>,
    settings: &Settings,
    idle: &[(String, String, String)],
) -> PResult<Vec<AssistanceClaimPlan>> {
    use crate::board::{demand, workshop};
    if idle.is_empty() || !demand::allowed(settings) {
        return Ok(Vec::new());
    }
    let mut plans = Vec::new();
    let checks = ant3_storage::repositories::selfselect::assistance_checks(tx)?;
    for (root, start, key, owner) in checks {
        let trail = demand::trail(start, &key);
        let Some(trace) = crate::traces::trace_view(tx, &root, &trail)? else {
            continue;
        };
        let strength = trace["strength"].as_f64().unwrap_or_default();
        if strength <= 0.
            || strength < settings.traces.perception_threshold
            || start != workshop::cycle(tx, &root)?
            || workshop::goal(tx, &root)?["can_recruit"] != true
        {
            continue;
        }
        let crowd = ant3_storage::repositories::selfselect::task_count(tx, &root)?;
        let stimulus = crate::division::stimulus(strength, crowd);
        for (agent, preset, version) in idle {
            if !AntKind::takes_ordinary_work(preset, version) {
                continue;
            }
            let Some(raw) = ant3_storage::repositories::selfselect::ready_snapshot(tx, agent)?
            else {
                continue;
            };
            let config = ant3_plugin_api::execution::Configuration::from_snapshot(
                &serde_json::from_str(&raw)?,
            )?;
            let kind = AntKind::from_preset(preset, version);
            let permissions =
                settings.effective_permissions(tx, kind.unwrap_or(AntKind::Worker))?;
            if config.agent_only
                || !config.allows_tool(kind == Some(AntKind::Queen), permissions, "web_fetch")
            {
                continue;
            }
            let threshold = crate::division::evidence(tx, preset, version)?["response_threshold"]
                .as_f64()
                .unwrap_or(0.5);
            if !accepts_check(
                &root,
                &trail,
                trace["deposits"].as_i64(),
                agent,
                stimulus,
                threshold,
            ) {
                continue;
            }
            let work = match demand::recruit(tx, &root, start, &owner, &key) {
                Ok(work) => work,
                Err(e) if e.0 == 409 => break,
                Err(e) => return Err(e),
            };
            if work["created"] == true {
                plans.push(AssistanceClaimPlan {
                    task: work["task_id"].as_str().unwrap().to_owned(),
                    root: root.clone(),
                    agent: agent.clone(),
                    preset: preset.clone(),
                    version: version.clone(),
                    stimulus,
                    threshold,
                });
            }
            break;
        }
    }
    Ok(plans)
}

impl Store {
    /// Run one self-selection sweep with an explicit mode flag.
    pub fn self_select_sweep(&self, on: bool) -> PResult<()> {
        if !on {
            return self.database().disable_self_selection(now());
        }
        let at = now();
        let settings = self.settings_config()?;
        let enabled = self.board_transaction(|tx| prepare_enabled(tx, true, &settings))?;
        if !enabled {
            return Ok(());
        }
        self.claim_open_from_storage(&settings, at)?;
        let idle = self
            .database()
            .self_select_candidates(at)?
            .agents
            .into_iter()
            .map(|agent| (agent.instance, agent.preset, agent.version))
            .collect::<Vec<_>>();
        let plans = self.board_transaction(|tx| respond_to_checks(tx, &settings, &idle))?;
        for plan in plans {
            self.apply_assistance_claim(plan)?;
        }
        Ok(())
    }

    fn apply_assistance_claim(&self, plan: AssistanceClaimPlan) -> PResult<()> {
        let claim = Claim {
            task_id: &plan.task,
            root: &plan.root,
            agent: &plan.agent,
            preset: &plan.preset,
            version: &plan.version,
            stimulus: plan.stimulus,
            threshold: plan.threshold,
        };
        let input = claim.input();
        let reason = claim.reason();
        let run = new_id();
        self.database().claim_self_selected(
            &ant3_storage::repositories::selfselect::SelfSelectedClaim {
                task: claim.task_id,
                root: claim.root,
                agent: claim.agent,
                preset: claim.preset,
                version: claim.version,
                input: &input,
                reason: &reason,
                run: &run,
                stimulus: claim.stimulus,
                threshold: claim.threshold,
                at: now(),
            },
        )
    }

    fn claim_open_from_storage(&self, settings: &Settings, at: i64) -> PResult<()> {
        let candidates = self.database().self_select_candidates(at)?;
        let mut draw = Draw::new(at as u64);
        let mut claimed_agents = HashSet::new();
        for task in candidates.tasks {
            let strength = ant3_core::algorithms::traces::effective_strength_with(
                task.strength,
                task.updated_at,
                at,
                settings.traces.half_life_ms(),
            );
            let stimulus = crate::division::stimulus(strength, task.crowd);
            for agent in &candidates.agents {
                if claimed_agents.contains(&agent.instance)
                    || !AntKind::takes_ordinary_work(&agent.preset, &agent.version)
                {
                    continue;
                }
                if !task.required_tools.is_empty() {
                    let kind = AntKind::from_preset(&agent.preset, &agent.version);
                    let config = ant3_plugin_api::execution::Configuration::from_snapshot(
                        &serde_json::from_str(&agent.snapshot)?,
                    )?;
                    let permissions = settings.effective_permissions_from_storage(
                        self.database(),
                        kind.unwrap_or(AntKind::Worker),
                    )?;
                    if config.agent_only
                        || !task.required_tools.iter().all(|tool| {
                            config.allows_tool(kind == Some(AntKind::Queen), permissions, tool)
                        })
                    {
                        continue;
                    }
                }
                let base = ant3_core::algorithms::division::response_threshold(
                    agent.successes,
                    agent.failures,
                );
                let efficiency = ant3_core::algorithms::division::efficiency(
                    agent.successes,
                    agent.energy_spent,
                    2_000,
                );
                let threshold =
                    ant3_core::algorithms::division::cost_adjusted_threshold(base, efficiency);
                if !draw.accepts(stimulus, threshold) {
                    continue;
                }
                let claim = Claim {
                    task_id: &task.task,
                    root: &task.root,
                    agent: &agent.instance,
                    preset: &agent.preset,
                    version: &agent.version,
                    stimulus,
                    threshold,
                };
                let input = claim.input();
                let reason = claim.reason();
                let run = new_id();
                match self.database().claim_self_selected(
                    &ant3_storage::repositories::selfselect::SelfSelectedClaim {
                        task: claim.task_id,
                        root: claim.root,
                        agent: claim.agent,
                        preset: claim.preset,
                        version: claim.version,
                        input: &input,
                        reason: &reason,
                        run: &run,
                        stimulus: claim.stimulus,
                        threshold: claim.threshold,
                        at,
                    },
                ) {
                    Ok(()) => {
                        claimed_agents.insert(agent.instance.clone());
                        break;
                    }
                    Err(e) if e.1 == "board_task_already_claimed" => break,
                    Err(e) => return Err(e),
                }
            }
        }
        Ok(())
    }
    /// Operator view of the wandering pool and colony energy.
    pub fn swarm_pool(&self) -> PResult<Value> {
        let peers = self.database().swarm_pool()?;
        let settings = self.settings_config()?;
        Ok(json!({
            "enabled": settings.self_select.enabled,
            "peers": peers,
            "pool_max": settings.self_select.pool_max,
        }))
    }
}
