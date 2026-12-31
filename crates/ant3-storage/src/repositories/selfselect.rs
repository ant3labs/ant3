//! Storage-owned read models and mutations for the wandering self-selection pool.
use crate::PResult;
use rusqlite::{OptionalExtension, Transaction, params};
use serde_json::Value;

pub struct SelfSelectTaskCandidate {
    pub task: String,
    pub root: String,
    pub strength: f64,
    pub updated_at: i64,
    pub crowd: usize,
    pub required_tools: Vec<String>,
}

pub struct SelfSelectAgentCandidate {
    pub instance: String,
    pub preset: String,
    pub version: String,
    pub snapshot: String,
    pub successes: u32,
    pub failures: u32,
    pub energy_spent: i64,
}

pub struct SelfSelectCandidates {
    pub tasks: Vec<SelfSelectTaskCandidate>,
    pub agents: Vec<SelfSelectAgentCandidate>,
}

pub struct SelfSelectedClaim<'a> {
    pub task: &'a str,
    pub root: &'a str,
    pub agent: &'a str,
    pub expected_snapshot: &'a str,
    pub preset: &'a str,
    pub version: &'a str,
    pub input: &'a str,
    pub reason: &'a str,
    pub run: &'a str,
    pub stimulus: f64,
    pub threshold: f64,
    pub at: i64,
}

pub struct PoolTarget {
    pub preset: String,
    pub target: usize,
}

pub fn unbound_instances(tx: &Transaction<'_>) -> PResult<Vec<(String, String, String)>> {
    let mut statement = tx.prepare(
        "SELECT i.id,i.preset_name,i.preset_version FROM instances i JOIN fleets f ON f.id=i.fleet_id
         LEFT JOIN swarm_incarnations a ON a.instance_id=i.id
         WHERE f.wandering=1 AND i.state IN ('ready','busy') AND a.instance_id IS NULL
         ORDER BY i.created_at,i.rowid",
    )?;
    statement
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(Into::into)
}

pub fn reusable_agent(
    tx: &Transaction<'_>,
    name: &str,
    version: &str,
) -> PResult<Option<(String, i64)>> {
    Ok(tx.query_row(
        "SELECT a.agent_id,a.epoch+1 FROM swarm_incarnations a JOIN instances i ON i.id=a.instance_id
         WHERE i.state='terminated' AND i.preset_name=? AND i.preset_version=?
         AND NOT EXISTS(SELECT 1 FROM swarm_incarnations n JOIN instances j ON j.id=n.instance_id
             WHERE n.agent_id=a.agent_id AND (n.epoch>a.epoch OR j.state<>'terminated'))
         ORDER BY i.created_at DESC,a.agent_id LIMIT 1",
        params![name,version], |row| Ok((row.get(0)?,row.get(1)?)),
    ).optional()?)
}

pub fn bind_instance(tx: &Transaction<'_>, instance: &str, agent: &str, epoch: i64) -> PResult<()> {
    tx.execute(
        "INSERT INTO swarm_incarnations(instance_id,agent_id,epoch) VALUES(?,?,?)",
        params![instance, agent, epoch],
    )?;
    Ok(())
}

pub fn idle_wandering(tx: &Transaction<'_>) -> PResult<Vec<(String, String)>> {
    let mut statement = tx.prepare(
        "SELECT i.id,i.preset_name FROM instances i WHERE i.state='ready' AND EXISTS(
         SELECT 1 FROM fleet_slots s JOIN fleets f ON f.id=s.fleet_id WHERE s.instance_id=i.id AND f.wandering=1)",
    )?;
    statement
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(Into::into)
}

pub fn standing_for_preset(tx: &Transaction<'_>, preset: &str, active: bool) -> PResult<usize> {
    let states = if active {
        "('ready','busy')"
    } else {
        "('ready')"
    };
    Ok(tx.query_row(&format!(
        "SELECT count(*) FROM instances i WHERE i.preset_name=? AND i.state IN {states} AND EXISTS(
         SELECT 1 FROM fleet_slots s JOIN fleets f ON f.id=s.fleet_id WHERE s.instance_id=i.id AND f.wandering=1)"
    ), [preset], |row| row.get(0))?)
}

pub fn latest_preset_version(tx: &Transaction<'_>, preset: &str) -> PResult<Option<String>> {
    Ok(tx.query_row(
        "SELECT version FROM presets WHERE name=? AND retired=0 ORDER BY created_at DESC LIMIT 1",
        [preset], |row| row.get(0),
    ).optional()?)
}

pub fn set_fleet_wandering(tx: &Transaction<'_>, fleet: &str) -> PResult<()> {
    tx.execute("UPDATE fleets SET wandering=1 WHERE id=?", [fleet])?;
    Ok(())
}

pub fn wandering_ready_count(tx: &Transaction<'_>) -> PResult<usize> {
    Ok(tx.query_row(
        "SELECT count(*) FROM instances i WHERE i.state='ready' AND EXISTS(
         SELECT 1 FROM fleet_slots s JOIN fleets f ON f.id=s.fleet_id WHERE s.instance_id=i.id AND f.wandering=1)",
        [], |row| row.get(0))?)
}

pub fn ready_wandering_instances(tx: &Transaction<'_>) -> PResult<Vec<(String, String, String)>> {
    let mut statement = tx.prepare(
        "SELECT i.id,i.preset_name,i.preset_version FROM instances i WHERE i.state='ready' AND EXISTS(
         SELECT 1 FROM fleet_slots s JOIN fleets f ON f.id=s.fleet_id WHERE s.instance_id=i.id AND f.wandering=1)
         ORDER BY i.created_at,i.rowid",
    )?;
    statement
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(Into::into)
}

pub fn open_demand(tx: &Transaction<'_>) -> PResult<bool> {
    Ok(tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM board_assists a JOIN board_tasks b ON b.id=a.root_id WHERE b.state='running' AND a.taken_by IS NULL
         UNION ALL SELECT 1 FROM board_probes p JOIN board_tasks b ON b.id=p.root_id WHERE b.state='running' AND b.run_id=p.offered_by)",
        [], |row| row.get(0))?)
}

pub fn open_tasks(tx: &Transaction<'_>) -> PResult<Vec<(String, String)>> {
    let mut statement = tx.prepare(
        "SELECT id,root_id FROM board_tasks WHERE collaboration=1 AND state='pending' AND route_state='unassigned'
         AND root_id IN (SELECT id FROM board_tasks WHERE energy_budget+energy_refunded-energy_spent-energy_reserved>0)
         ORDER BY created_at,rowid LIMIT 32",
    )?;
    statement
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(Into::into)
}

pub fn active_crowd(tx: &Transaction<'_>, root: &str) -> PResult<usize> {
    Ok(tx.query_row(
        "SELECT count(*) FROM board_members a JOIN runs r ON r.id=a.run_id WHERE a.root_id=? AND r.state IN ('queued','running','waiting')",
        [root], |row| row.get(0))?)
}

pub fn instance_state(tx: &Transaction<'_>, instance: &str) -> PResult<String> {
    Ok(tx.query_row(
        "SELECT state FROM instances WHERE id=?",
        [instance],
        |row| row.get(0),
    )?)
}

pub fn instance_snapshot(tx: &Transaction<'_>, instance: &str) -> PResult<String> {
    Ok(tx.query_row(
        "SELECT snapshot FROM instances WHERE id=?",
        [instance],
        |row| row.get(0),
    )?)
}

pub fn assistance_checks(tx: &Transaction<'_>) -> PResult<Vec<(String, i64, String, String)>> {
    let mut statement = tx.prepare(
        "SELECT a.root_id,a.cycle,a.gap_key,a.offered_by FROM board_assists a
         JOIN board_coverage c USING(root_id,cycle,gap_key) JOIN board_tasks b ON b.id=a.root_id
         JOIN runs r ON r.id=b.run_id WHERE c.status='open' AND a.taken_by IS NULL AND b.state='running'
         AND b.collaboration=1 AND r.cancel_requested=0 AND r.state='running' AND r.id=a.offered_by
         UNION ALL SELECT p.root_id,p.cycle,p.gap_key,p.offered_by FROM board_probes p
         JOIN board_tasks b ON b.id=p.root_id JOIN runs r ON r.id=b.run_id
         WHERE b.state='running' AND b.collaboration=1 AND r.state='running'
         AND r.cancel_requested=0 AND r.id=p.offered_by
         AND NOT EXISTS(SELECT 1 FROM board_coverage c WHERE c.root_id=p.root_id AND c.cycle=p.cycle)
         AND NOT EXISTS(SELECT 1 FROM board_opportunities o WHERE o.root_id=p.root_id AND o.cycle=p.cycle)",
    )?;
    statement
        .query_map([], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
        })?
        .collect::<Result<Vec<_>, _>>()
        .map_err(Into::into)
}

pub fn task_count(tx: &Transaction<'_>, root: &str) -> PResult<usize> {
    Ok(tx.query_row("SELECT count(*) FROM board_tasks WHERE root_id=? AND state IN ('pending','running','waiting','staged')", [root], |row| row.get(0))?)
}

pub fn ready_snapshot(tx: &Transaction<'_>, agent: &str) -> PResult<Option<String>> {
    Ok(tx
        .query_row(
            "SELECT snapshot FROM instances WHERE id=? AND state='ready'",
            [agent],
            |row| row.get(0),
        )
        .optional()?)
}

pub fn swarm_pool(tx: &Transaction<'_>) -> PResult<Vec<Value>> {
    let mut statement = tx.prepare(
        "SELECT json_object('instance_id',i.id,'agent_id',coalesce(ai.ant_id,a.agent_id,i.id),'ant_id',ai.ant_id,'ant_number',ai.ant_number,'epoch',coalesce(a.epoch,1),
         'preset_name',i.preset_name,'preset_version',i.preset_version,'state',i.state)
         FROM instances i LEFT JOIN swarm_incarnations a ON a.instance_id=i.id LEFT JOIN ant_instances ai ON ai.instance_id=i.id WHERE i.state IN ('ready','busy')
         AND EXISTS(SELECT 1 FROM fleet_slots s JOIN fleets f ON f.id=s.fleet_id WHERE s.instance_id=i.id AND f.wandering=1)
         ORDER BY i.created_at",
    )?;
    statement
        .query_map([], |row| row.get::<_, String>(0))?
        .map(|row| Ok(serde_json::from_str(&row?)?))
        .collect()
}

impl crate::Database {
    pub fn prepare_wandering_pool(&self, targets: &[PoolTarget], at: i64) -> PResult<()> {
        self.immediate_transaction(|tx| {
            crate::repositories::plugin_state::require_enabled(tx)?;
            crate::repositories::presets::refresh_wandering_runtime_tx(tx)?;
            for (instance, name, version) in unbound_instances(tx)? {
                let (agent, epoch) =
                    reusable_agent(tx, &name, &version)?.unwrap_or_else(|| (instance.clone(), 1));
                bind_instance(tx, &instance, &agent, epoch)?;
            }
            crate::repositories::ants::ensure_initial_colony_tx(tx, at)?;
            for (agent, preset) in idle_wandering(tx)? {
                let alive_cap = crate::repositories::ants::alive_count_for_preset_tx(tx, &preset)?;
                let target = targets
                    .iter()
                    .find(|item| item.preset == preset)
                    .map_or(0, |item| item.target)
                    .min(alive_cap);
                if standing_for_preset(tx, &preset, false)? > target {
                    crate::repositories::lifecycle::drain_tx(tx, &agent, false, at)?;
                    crate::repositories::events::append_tx(
                        tx,
                        "swarm.peer_retired",
                        &agent,
                        &serde_json::json!({
                            "preset_name":preset,
                            "reason":"reproduction_target"
                        }),
                        at,
                    )?;
                }
            }
            Ok(())
        })
    }

    pub fn wandering_spawn_candidates(
        &self,
        targets: &[(String, usize)],
        max_instances: usize,
    ) -> PResult<Vec<(String, String, usize)>> {
        self.transaction(|tx| {
            let mut quota = crate::repositories::fleets::quota_used(tx)?;
            let mut candidates = Vec::new();
            crate::repositories::ants::ensure_initial_colony_tx(tx, crate::now())?;
            for (preset, target) in targets {
                let alive_cap = crate::repositories::ants::alive_count_for_preset_tx(tx, preset)?;
                let effective_target = (*target).min(alive_cap);
                if effective_target == 0 || quota >= max_instances || standing_for_preset(tx, preset, true)? >= effective_target {
                    continue;
                }
                let Some(version) = latest_preset_version(tx, preset)? else {
                    continue;
                };
                candidates.push((preset.clone(), version, *target));
                quota += 1;
            }
            Ok(candidates)
        })
    }

    pub fn swarm_pool(&self) -> PResult<Vec<Value>> {
        self.transaction(swarm_pool)
    }

    pub fn disable_self_selection(&self, at: i64) -> PResult<()> {
        self.immediate_transaction(|tx| {
            for (instance, _) in idle_wandering(tx)? {
                crate::repositories::lifecycle::drain_tx(tx, &instance, false, at)?;
            }
            Ok(())
        })
    }

    pub fn self_select_candidates(&self, at: i64) -> PResult<SelfSelectCandidates> {
        self.transaction(|tx| {
            let mut tasks = Vec::new();
            for (task, root) in open_tasks(tx)? {
                let (budget, reserved, spent, refunded) =
                    crate::repositories::energy::balance(tx, &root)?;
                if budget + refunded - spent - reserved <= 0 {
                    continue;
                }
                if crate::repositories::board::cooled_at(tx, &task)?.is_some_and(|until| until > at)
                {
                    continue;
                }
                let (strength, updated_at) = crate::repositories::traces::view(tx, &root, &task)?
                    .map(|(_, strength, _, _, updated_at)| (strength, updated_at))
                    .unwrap_or_default();
                let crowd = active_crowd(tx, &root)?;
                tasks.push(SelfSelectTaskCandidate {
                    task: task.clone(),
                    root,
                    strength,
                    updated_at,
                    crowd,
                    required_tools: crate::repositories::board::task_tools(tx, &task)?,
                });
            }
            let mut agents = Vec::new();
            for (instance, preset, version) in ready_wandering_instances(tx)? {
                let snapshot = instance_snapshot(tx, &instance)?;
                let (successes, failures, energy_spent) =
                    crate::repositories::experience::stats(tx, &preset, &version)?;
                agents.push(SelfSelectAgentCandidate {
                    instance,
                    preset,
                    version,
                    snapshot,
                    successes,
                    failures,
                    energy_spent,
                });
            }
            Ok(SelfSelectCandidates { tasks, agents })
        })
    }

    pub fn claim_self_selected(&self, claim: &SelfSelectedClaim<'_>) -> PResult<()> {
        self.immediate_transaction(|tx| {
            crate::repositories::plugin_state::require_enabled(tx)?;
            if ready_snapshot(tx, claim.agent)?.as_deref() != Some(claim.expected_snapshot) {
                return Err(crate::fault(409, "self_select_candidate_changed"));
            }
            crate::repositories::ants::acquire_ant_for_instance_tx(
                tx,
                claim.agent,
                claim.preset,
                claim.version,
                claim.at,
                false,
            )?;
            crate::repositories::board_transitions::claim_self_selected(
                tx,
                crate::repositories::board_transitions::SelfSelection {
                    task: claim.task,
                    agent: claim.agent,
                    run: claim.run,
                    preset: claim.preset,
                    version: claim.version,
                    input: claim.input,
                    reason: claim.reason,
                    at: claim.at,
                },
            )?;
            let (budget, reserved, spent, refunded) =
                crate::repositories::energy::balance(tx, claim.root)?;
            if budget + refunded - spent - reserved <= 0 {
                return Err(crate::fault(409, "energy_exhausted"));
            }
            crate::repositories::board_transitions::invite_member(
                tx,
                claim.agent,
                claim.root,
                claim.task,
                claim.run,
                claim.at,
            )?;
            crate::repositories::events::append_tx(
                tx,
                "swarm.self_selected",
                claim.task,
                &serde_json::json!({
                    "instance_id":claim.agent,
                    "preset_name":claim.preset,
                    "run_id":claim.run,
                    "stimulus":claim.stimulus,
                    "threshold":claim.threshold
                }),
                claim.at,
            )?;
            crate::repositories::events::append_tx(
                tx,
                "run.queued",
                claim.run,
                &serde_json::json!({
                    "instance_id":claim.agent,
                    "board_task_id":claim.task,
                    "self_selected":true
                }),
                claim.at,
            )
        })
    }

    pub fn assistance_checks(&self) -> PResult<Vec<(String, i64, String, String)>> {
        self.transaction(assistance_checks)
    }

    pub fn self_select_task_count(&self, root: &str) -> PResult<usize> {
        self.transaction(|tx| task_count(tx, root))
    }

    pub fn self_select_ready_snapshot(&self, agent: &str) -> PResult<Option<String>> {
        self.transaction(|tx| ready_snapshot(tx, agent))
    }
}
