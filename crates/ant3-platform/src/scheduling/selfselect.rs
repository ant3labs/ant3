//! Self-selection: idle peers claim work themselves; no central classifier.
//!
//! A wandering pool of ready instances (composition reproduced from verified
//! experience) scans open tasks. Each idle peer responds to a task with the
//! classic threshold probability against its own cost-adjusted threshold;
//! responding peers race to claim atomically. The control plane enforces
//! only physics: capacity, energy reservation, atomicity. Idle wandering
//! is unbilled. Presets with failures and no verified success can retire.
use crate::{
    domain::*,
    settings::{SelfSelectSettings, Settings},
    store::{Store, event},
};
use rusqlite::{OptionalExtension, Transaction, params};
use serde_json::{Value, json};

pub use ant3_core::algorithms::division::{pool_targets, responds};

fn experience(tx: &Transaction<'_>) -> PResult<Vec<(String, u32, u32)>> {
    // Only presets whose model protocol can actually run are eligible; the
    // demo protocol is test-only and handled by the caller's fixture path.
    let mut stmt = tx.prepare(
        "SELECT p.name,p.version,coalesce(e.successes,0),coalesce(e.failures,0) FROM presets p LEFT JOIN swarm_experience e ON e.preset_name=p.name AND e.preset_version=p.version WHERE p.retired=0 ORDER BY p.name,p.version",
    )?;
    let rows = stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, u32>(2)?,
                r.get::<_, u32>(3)?,
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows
        .into_iter()
        .filter(|(name, version, _, _)| AntKind::takes_ordinary_work(name, version))
        .map(|(name, _, successes, failures)| (name, successes, failures))
        .collect())
}

// Keep the identity of each active ant on upgrade. A new execution instance
// may inherit a retired ant of the same preset, never its context or grants.
// The sweep holds the board write transaction throughout selection and insert.
fn bind_agents(tx: &Transaction<'_>) -> PResult<()> {
    let mut stmt = tx.prepare(
        "SELECT i.id,i.preset_name,i.preset_version FROM instances i JOIN fleets f ON f.id=i.fleet_id
         LEFT JOIN swarm_incarnations a ON a.instance_id=i.id
         WHERE f.wandering=1 AND i.state IN ('ready','busy') AND a.instance_id IS NULL
         ORDER BY i.created_at,i.rowid")?;
    let new = stmt.query_map([], |r| Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?)))?
        .collect::<Result<Vec<_>,_>>()?;
    for (id, name, version) in new {
        let (agent, epoch) = tx.query_row(
            "SELECT a.agent_id,a.epoch+1 FROM swarm_incarnations a JOIN instances i ON i.id=a.instance_id
             WHERE i.state='terminated' AND i.preset_name=? AND i.preset_version=?
             AND NOT EXISTS(SELECT 1 FROM swarm_incarnations n JOIN instances j ON j.id=n.instance_id
                 WHERE n.agent_id=a.agent_id AND (n.epoch>a.epoch OR j.state<>'terminated'))
             ORDER BY i.created_at DESC,a.agent_id LIMIT 1",
             params![name,version], |r| Ok((r.get::<_,String>(0)?,r.get::<_,i64>(1)?))
        ).optional()?.unwrap_or_else(|| (id.clone(),1));
        tx.execute("INSERT INTO swarm_incarnations(instance_id,agent_id,epoch) VALUES(?,?,?)",params![id,agent,epoch])?;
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
    let mut stmt = tx.prepare(
        "SELECT i.id,i.preset_name FROM instances i WHERE i.state='ready' AND EXISTS(SELECT 1 FROM fleet_slots s JOIN fleets f ON f.id=s.fleet_id WHERE s.instance_id=i.id AND f.wandering=1)",
    )?;
    let idle = stmt
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
        .collect::<Result<Vec<_>, _>>()?;
    drop(stmt);
    for (agent, preset) in &idle {
        let target = targets
            .iter()
            .find(|(n, _)| n == preset)
            .map(|(_, n)| *n)
            .unwrap_or(0);
        let standing: usize = tx.query_row(
            "SELECT count(*) FROM instances i WHERE i.preset_name=? AND i.state='ready' AND EXISTS(SELECT 1 FROM fleet_slots s JOIN fleets f ON f.id=s.fleet_id WHERE s.instance_id=i.id AND f.wandering=1)",
            [preset],
            |r| r.get(0),
        )?;
        if standing > target {
            crate::lifecycle::drain(tx, agent, false)?;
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
        let standing: usize = tx.query_row(
            "SELECT count(*) FROM instances i WHERE i.preset_name=? AND i.state IN ('ready','busy') AND EXISTS(SELECT 1 FROM fleet_slots s JOIN fleets f ON f.id=s.fleet_id WHERE s.instance_id=i.id AND f.wandering=1)",
            [preset],
            |r| r.get(0),
        )?;
        if standing >= *target {
            continue;
        }
        let version: Option<String> = tx
            .query_row(
                "SELECT version FROM presets WHERE name=? AND retired=0 ORDER BY created_at DESC LIMIT 1",
                [preset],
                |r| r.get(0),
            )
            .optional()?;
        let Some(version) = version else { continue };
        let quota = crate::fleets::quota_used(tx)?;
        if quota >= crate::limits::INSTANCES {
            break;
        }
        tx.execute_batch("SAVEPOINT wander_spawn;")?;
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
                tx.execute_batch("RELEASE wander_spawn;")?;
                // Tag the fleet as wandering stock so maintenance can find it.
                tx.execute(
                    "UPDATE fleets SET wandering=1 WHERE id=?",
                    [fleet["fleet_id"].as_str().unwrap()],
                )?;
                event(
                    tx,
                    "swarm.peer_spawned",
                    fleet["fleet_id"].as_str().unwrap(),
                    json!({"preset_name":preset,"target":target}),
                )?;
            }
            Err(_) => {
                tx.execute_batch("ROLLBACK TO wander_spawn; RELEASE wander_spawn;")?;
            }
        }
    }
    let standing: usize = tx.query_row(
        "SELECT count(*) FROM instances i WHERE i.state='ready' AND EXISTS(SELECT 1 FROM fleet_slots s JOIN fleets f ON f.id=s.fleet_id WHERE s.instance_id=i.id AND f.wandering=1)",
        [],
        |r| r.get(0),
    )?;
    Ok(standing)
}

/// One self-selection sweep: maintain the pool and let
/// each idle peer respond to open tasks by its own threshold.
pub(crate) fn sweep(tx: &Transaction<'_>) -> PResult<()> {
    let settings = Settings::load(tx)?;
    sweep_with_settings(tx, settings.self_select.enabled, &settings)
}

/// Explicit-mode sweep (tests and operator overrides pass the flag directly).
pub(crate) fn sweep_with(tx: &Transaction<'_>, on: bool) -> PResult<()> {
    let settings = Settings::load(tx)?;
    sweep_with_settings(tx, on, &settings)
}

fn sweep_with_settings(tx: &Transaction<'_>, on: bool, settings: &Settings) -> PResult<()> {
    if !on {
        // Do not hold capacity after the operator leaves self-selection mode.
        // Busy instances keep their leases and settle normally.
        let mut stmt = tx.prepare(
            "SELECT i.id FROM instances i JOIN fleets f ON i.fleet_id=f.id
            WHERE f.wandering=1 AND i.state='ready'",
        )?;
        let idle = stmt
            .query_map([], |r| r.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        for agent in idle {
            crate::lifecycle::drain(tx, &agent, false)?;
        }
        return Ok(());
    }
    maintain_pool(tx, &settings.self_select)?;
    bind_agents(tx)?;
    // Open tasks: pending, unassigned, funded, cooled — same physics as routing.
    let mut stmt = tx.prepare(
        "SELECT id,root_id FROM board_tasks WHERE collaboration=1 AND state='pending' AND route_state='unassigned' AND root_id IN (SELECT id FROM board_tasks WHERE energy_budget+energy_refunded-energy_spent-energy_reserved>0) ORDER BY created_at,rowid LIMIT 32",
    )?;
    let open = stmt
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
        .collect::<Result<Vec<_>, _>>()?;
    drop(stmt);
    if open.is_empty() && !tx.query_row("SELECT EXISTS(SELECT 1 FROM board_assists a JOIN board_tasks b ON b.id=a.root_id WHERE b.state='running' AND a.taken_by IS NULL
        UNION ALL SELECT 1 FROM board_probes p JOIN board_tasks b ON b.id=p.root_id WHERE b.state='running' AND b.run_id=p.offered_by)",[],|r|r.get::<_,bool>(0))? {
        return Ok(());
    }
    let mut stmt = tx.prepare(
        "SELECT i.id,i.preset_name,i.preset_version FROM instances i WHERE i.state='ready' AND EXISTS(SELECT 1 FROM fleet_slots s JOIN fleets f ON f.id=s.fleet_id WHERE s.instance_id=i.id AND f.wandering=1) ORDER BY i.created_at,i.rowid",
    )?;
    let idle = stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    drop(stmt);
    let seed = now() as u64;
    let mut rng = seed.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut draw = || {
        rng = rng.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = rng;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^= z >> 31;
        z as f64 / u64::MAX as f64
    };
    for (task_id, root) in &open {
        if crate::energy::available(tx, root)? <= 0 {
            continue;
        }
        if !crate::board::cooled(tx, task_id)? {
            continue;
        }
        let strength = crate::traces::trace_view(tx, root, task_id)?
            .and_then(|v| v["strength"].as_f64())
            .unwrap_or(0.0);
        let crowd: usize = tx.query_row(
            "SELECT count(*) FROM board_members a JOIN runs r ON r.id=a.run_id WHERE a.root_id=? AND r.state IN ('queued','running','waiting')",
            [root],
            |r| r.get(0),
        )?;
        let stim = crate::division::stimulus(strength, crowd);
        let required = crate::board::task_tools(tx,task_id)?;
        for (agent, preset, version) in &idle {
            if !AntKind::takes_ordinary_work(preset, version) {
                continue;
            }
            if !required.is_empty() {
                let raw:String=tx.query_row("SELECT snapshot FROM instances WHERE id=?",[agent],|row|row.get(0))?;
                if !crate::board::capable(tx,settings,AntKind::from_preset(preset,version),
                    &serde_json::from_str(&raw)?,&required)? { continue; }
            }
            // Still idle? A previous claim in this sweep may have taken it.
            let state: String =
                tx.query_row("SELECT state FROM instances WHERE id=?", [agent], |r| {
                    r.get(0)
                })?;
            if state != "ready" {
                continue;
            }
            let threshold = crate::division::evidence(tx, preset, version)?["response_threshold"]
                .as_f64()
                .unwrap_or(0.5);
            if !responds(stim.max(0.2), threshold, draw()) {
                continue;
            }
            match claim_open(
                tx,
                Claim {
                    task_id,
                    root,
                    agent,
                    preset,
                    version,
                    stimulus: stim,
                    threshold,
                },
            ) {
                Ok(()) => break,
                Err(e) if e.1 == "board_task_already_claimed" => break,
                Err(e) => return Err(e),
            }
        }
    }
    respond_to_checks(tx, settings, &idle)
}

// Sample each peer once per signal revision. Repeated scheduler ticks do not
// increase a faint trail's probability of attracting help.
fn respond_to_checks(
    tx: &Transaction<'_>,
    settings: &Settings,
    idle: &[(String, String, String)],
) -> PResult<()> {
    use crate::board::{demand, workshop};
    use std::hash::{DefaultHasher, Hash, Hasher};
    if idle.is_empty() || !demand::allowed(settings) {
        return Ok(());
    }
    let mut stmt=tx.prepare("SELECT a.root_id,a.cycle,a.gap_key,a.offered_by FROM board_assists a
        JOIN board_coverage c USING(root_id,cycle,gap_key) JOIN board_tasks b ON b.id=a.root_id
        JOIN runs r ON r.id=b.run_id WHERE c.status='open' AND a.taken_by IS NULL AND b.state='running'
        AND b.collaboration=1 AND r.cancel_requested=0 AND r.state='running' AND r.id=a.offered_by
        UNION ALL SELECT p.root_id,p.cycle,p.gap_key,p.offered_by FROM board_probes p
        JOIN board_tasks b ON b.id=p.root_id JOIN runs r ON r.id=b.run_id
        WHERE b.state='running' AND b.collaboration=1 AND r.state='running'
        AND r.cancel_requested=0 AND r.id=p.offered_by
        AND NOT EXISTS(SELECT 1 FROM board_coverage c WHERE c.root_id=p.root_id AND c.cycle=p.cycle)
        AND NOT EXISTS(SELECT 1 FROM board_opportunities o WHERE o.root_id=p.root_id AND o.cycle=p.cycle)")?;
    let checks = stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?;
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
        let crowd:usize=tx.query_row("SELECT count(*) FROM board_tasks WHERE root_id=? AND state IN ('pending','running','waiting','staged')",[&root],|r|r.get(0))?;
        let stimulus = crate::division::stimulus(strength, crowd);
        for (agent, preset, version) in idle {
            if !AntKind::takes_ordinary_work(preset, version) {
                continue;
            }
            let Some(raw) = tx
                .query_row(
                    "SELECT snapshot FROM instances WHERE id=? AND state='ready'",
                    [agent],
                    |r| r.get::<_, String>(0),
                )
                .optional()?
            else {
                continue;
            };
            let config =
                crate::presets::Configuration::from_snapshot(&serde_json::from_str(&raw)?)?;
            let kind = AntKind::from_preset(preset, version);
            let permissions = settings.effective_permissions(tx,kind.unwrap_or(AntKind::Worker))?;
            if config.agent_only || !config.allows_tool(kind, permissions, "web_fetch") {
                continue;
            }
            let mut hash = DefaultHasher::new();
            (&root, &trail, trace["deposits"].as_i64(), agent).hash(&mut hash);
            let threshold = crate::division::evidence(tx, preset, version)?["response_threshold"]
                .as_f64()
                .unwrap_or(0.5);
            if !responds(stimulus, threshold, hash.finish() as f64 / u64::MAX as f64) {
                continue;
            }
            let work = match demand::recruit(tx, &root, start, &owner, &key) {
                Ok(work) => work,
                Err(e) if e.0 == 409 => break,
                Err(e) => return Err(e),
            };
            if work["created"] == true {
                claim_open(
                    tx,
                    Claim {
                        task_id: work["task_id"].as_str().unwrap(),
                        root: &root,
                        agent,
                        preset,
                        version,
                        stimulus,
                        threshold,
                    },
                )?;
            }
            break;
        }
    }
    Ok(())
}

struct Claim<'a> {
    task_id: &'a str,
    root: &'a str,
    agent: &'a str,
    preset: &'a str,
    version: &'a str,
    stimulus: f64,
    threshold: f64,
}
fn claim_open(tx: &Transaction<'_>, c: Claim<'_>) -> PResult<()> {
    let Claim {
        task_id,
        root,
        agent,
        preset,
        version,
        stimulus,
        threshold,
    } = c;
    let run = new_id();
    let input = format!(
        "Execute self-selected task {task_id}. Use the board to inspect its scope and any completed contributions."
    );
    // Insert the Run first: board_tasks.run_id references it. The task UPDATE
    // below is the atomic claim gate; a lost race rolls the Run back.
    tx.execute(
        "INSERT INTO runs(id,instance_id,state,input,created_at) VALUES(?,?,'queued',?,?)",
        params![run, agent, input, now()],
    )?;
    let changed = tx.execute(
        "UPDATE board_tasks SET state='running',route_state='self-selected',instance_id=?,run_id=?,preset_name=?,preset_version=?,route_reason=? WHERE id=? AND state='pending' AND route_state='unassigned'",
        params![agent, run, preset, version, format!("self-selected: stimulus {stimulus:.3} vs threshold {threshold:.3}"), task_id],
    )?;
    if changed != 1 {
        tx.execute("DELETE FROM runs WHERE id=?", [&run])?;
        return Err(fault(409, "board_task_already_claimed"));
    }
    tx.execute("UPDATE instances SET state='busy' WHERE id=?", [agent])?;
    crate::board::invite_member(tx, agent, root, task_id, &run)?;
    crate::energy::reserve(tx, root, &run)?;
    event(
        tx,
        "swarm.self_selected",
        task_id,
        json!({"instance_id":agent,"preset_name":preset,"run_id":run,"stimulus":stimulus,"threshold":threshold}),
    )?;
    event(
        tx,
        "run.queued",
        &run,
        json!({"instance_id":agent,"board_task_id":task_id,"self_selected":true}),
    )?;
    Ok(())
}

impl Store {
    /// Run one self-selection sweep with an explicit mode flag.
    pub fn self_select_sweep(&self, on: bool) -> PResult<()> {
        self.board_transaction(|tx| sweep_with(tx, on))
    }
    /// Operator view of the wandering pool and colony energy.
    pub fn swarm_pool(&self) -> PResult<Value> {
        self.transaction(|tx| {
            let mut stmt = tx.prepare(
                "SELECT json_object('instance_id',i.id,'agent_id',coalesce(a.agent_id,i.id),'epoch',coalesce(a.epoch,1),'preset_name',i.preset_name,'preset_version',i.preset_version,'state',i.state) FROM instances i LEFT JOIN swarm_incarnations a ON a.instance_id=i.id WHERE i.state IN ('ready','busy') AND EXISTS(SELECT 1 FROM fleet_slots s JOIN fleets f ON f.id=s.fleet_id WHERE s.instance_id=i.id AND f.wandering=1) ORDER BY i.created_at",
            )?;
            let peers = stmt
                .query_map([], |r| r.get::<_, String>(0))?
                .map(|r| Ok(serde_json::from_str::<Value>(&r?)?))
                .collect::<PResult<Vec<_>>>()?;
            let settings = Settings::load(tx)?;
            Ok(json!({
                "enabled": settings.self_select.enabled,
                "peers": peers,
                "pool_max": settings.self_select.pool_max,
            }))
        })
    }
}
