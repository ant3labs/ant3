//! Self-selection: idle peers claim work themselves; no central classifier.
//!
//! A wandering pool of ready instances (composition reproduced from verified
//! experience) scans open tasks. Each idle peer responds to a task with the
//! classic threshold probability against its own cost-adjusted threshold;
//! responding peers race to claim atomically. The control plane enforces
//! only physics: capacity, energy reservation, atomicity. Idle wandering
//! is unbilled. Presets with failures and no verified success can retire.
use crate::core_host::roles::AntKind;
use crate::identity::new_id;
use crate::{
    settings::{SelfSelectSettings, Settings},
    store::Store,
};
use ant3_storage::error::PResult;
use ant3_storage::now;
use serde_json::{Value, json};
use std::collections::HashSet;

pub use crate::core_host::algorithms::division::{pool_targets, responds};
use crate::core_host::scheduling::selfselect::{Claim, Draw, accepts_check};

fn wandering_targets(
    database: &ant3_storage::Database,
    cfg: &SelfSelectSettings,
) -> PResult<Vec<(String, usize)>> {
    let experience = database
        .active_experience_list()?
        .into_iter()
        .filter(|row| AntKind::takes_ordinary_work(&row.name, &row.version))
        .map(|row| (row.name, row.successes, row.failures))
        .collect::<Vec<_>>();
    Ok(
        crate::core_host::algorithms::division::pool_targets_with_limit(
            &experience,
            cfg.pool_max as usize,
            cfg.poor_failures as u32,
        ),
    )
}

struct AssistanceClaimPlan {
    task: String,
    root: String,
    agent: String,
    snapshot: String,
    preset: String,
    version: String,
    stimulus: f64,
    threshold: f64,
}

struct AssistanceRecruitPlan {
    owner: String,
    root: String,
    gap: String,
    command_key: String,
    fingerprint: String,
    agent: String,
    snapshot: String,
    preset: String,
    version: String,
    stimulus: f64,
    threshold: f64,
}

// Sample each peer once per signal revision. Repeated scheduler ticks do not
// increase a faint trail's probability of attracting help.
fn respond_to_checks(
    store: &Store,
    settings: &Settings,
    idle: &[(String, String, String)],
) -> PResult<Vec<AssistanceRecruitPlan>> {
    use crate::board::demand;
    if idle.is_empty() || !demand::allowed(settings) {
        return Ok(Vec::new());
    }
    let mut plans = Vec::new();
    let database = store.database();
    let checks = database.assistance_checks()?;
    for (root, start, key, owner) in checks {
        let trail = demand::trail(start, &key);
        let Some((_, raw_strength, deposits, _, updated_at)) =
            database.trace_view(&root, &trail)?
        else {
            continue;
        };
        let strength = crate::core_host::algorithms::traces::effective_strength_with(
            raw_strength,
            updated_at,
            now(),
            settings.traces.half_life_ms(),
        );
        if strength <= 0.
            || strength < settings.traces.perception_threshold
            || start != database.workshop_cycle(&root)?
            || database.workshop_goal(&root)?["can_recruit"] != true
        {
            continue;
        }
        let crowd = database.self_select_task_count(&root)?;
        let stimulus = crate::division::stimulus(strength, crowd);
        for (agent, preset, version) in idle {
            if !AntKind::takes_ordinary_work(preset, version) {
                continue;
            }
            let Some(raw) = database.self_select_ready_snapshot(agent)? else {
                continue;
            };
            let config = ant3_plugin_api::execution::Configuration::from_snapshot(
                &serde_json::from_str(&raw)?,
            )?;
            let kind = AntKind::from_preset(preset, version);
            let permissions = settings
                .effective_permissions_from_storage(database, kind.unwrap_or(AntKind::Worker))?;
            if !store.supports_required_tools(&config, kind, permissions, &["web.read".into()])? {
                continue;
            }
            let threshold = store.preset_evidence(preset, version)?["response_threshold"]
                .as_f64()
                .unwrap_or(0.5);
            if !accepts_check(&root, &trail, Some(deposits), agent, stimulus, threshold) {
                continue;
            }
            let action = crate::board::SwarmAction::Recruit {
                gap_key: key.clone(),
            };
            plans.push(AssistanceRecruitPlan {
                owner: owner.clone(),
                root: root.clone(),
                gap: key.clone(),
                command_key: format!("selfselect:{start}:{key}"),
                fingerprint: serde_json::to_string(&action)?,
                agent: agent.clone(),
                snapshot: raw,
                preset: preset.clone(),
                version: version.clone(),
                stimulus,
                threshold,
            });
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
        if !self.database().core_enabled()? {
            return Ok(());
        }
        let targets = wandering_targets(self.database(), &settings.self_select)?;
        let storage_targets = targets
            .iter()
            .map(
                |(preset, target)| ant3_storage::repositories::selfselect::PoolTarget {
                    preset: preset.clone(),
                    target: *target,
                },
            )
            .collect::<Vec<_>>();
        self.database()
            .prepare_wandering_pool(&storage_targets, at)?;
        for (preset, version, target) in self
            .database()
            .wandering_spawn_candidates(&targets, crate::limits::INSTANCES)?
        {
            let plan = crate::fleets::FleetPlan {
                preset_name: preset.clone(),
                preset_version: version,
                count: 1,
                mode: "finite".into(),
                ttl_seconds: None,
                parameters: Default::default(),
            };
            let _fleet = match self.create_wandering_fleet(
                &plan,
                &format!("wander-{}-{}", preset, uuid::Uuid::new_v4()),
                target,
            ) {
                Ok(fleet) => fleet,
                Err(error) if error.1 == "instance_quota_exceeded" => break,
                Err(error) => return Err(error),
            };
        }
        self.claim_open_from_storage(&settings, at)?;
        let idle = self
            .database()
            .self_select_candidates(at)?
            .agents
            .into_iter()
            .map(|agent| (agent.instance, agent.preset, agent.version))
            .collect::<Vec<_>>();
        let plans = respond_to_checks(self, &settings, &idle)?;
        for candidate in plans {
            let work = self.recruit_for_run(
                &candidate.owner,
                &candidate.gap,
                &candidate.command_key,
                &candidate.fingerprint,
            )?;
            if work["created"] == true {
                let result = self.apply_assistance_claim(AssistanceClaimPlan {
                    task: work["task_id"].as_str().unwrap().to_owned(),
                    root: candidate.root,
                    agent: candidate.agent,
                    snapshot: candidate.snapshot,
                    preset: candidate.preset,
                    version: candidate.version,
                    stimulus: candidate.stimulus,
                    threshold: candidate.threshold,
                });
                if let Err(error) = result
                    && !matches!(error.1.as_str(), "self_select_candidate_changed" | "ant_pool_busy")
                {
                    return Err(error);
                }
            }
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
                expected_snapshot: &plan.snapshot,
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
            let strength = crate::core_host::algorithms::traces::effective_strength_with(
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
                    if !self.supports_required_tools(
                        &config,
                        kind,
                        permissions,
                        &task.required_tools,
                    )? {
                        continue;
                    }
                }
                let base = crate::core_host::algorithms::division::response_threshold(
                    agent.successes,
                    agent.failures,
                );
                let efficiency = crate::core_host::algorithms::division::efficiency(
                    agent.successes,
                    agent.energy_spent,
                    2_000,
                );
                let threshold = crate::core_host::algorithms::division::cost_adjusted_threshold(
                    base, efficiency,
                );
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
                        expected_snapshot: &agent.snapshot,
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
                    Err(e) if matches!(e.1.as_str(), "self_select_candidate_changed" | "ant_pool_busy") => continue,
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
