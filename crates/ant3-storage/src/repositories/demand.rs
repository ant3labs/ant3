//! Storage-owned event observations for research demand signals.
use crate::PResult;
use rusqlite::{OptionalExtension, Transaction, params};

pub fn active_root_for_run(tx: &Transaction<'_>, run: &str) -> PResult<Option<String>> {
    Ok(tx.query_row(
        "SELECT t.id FROM board_tasks t JOIN runs r ON t.run_id=r.id WHERE r.id=? AND t.parent_id IS NULL AND t.state='running' AND t.collaboration=1 AND r.state='running' AND r.cancel_requested=0",
        [run], |row| row.get(0),
    ).optional()?)
}

pub type DemandObservation = (i64, Option<String>, Option<String>, bool);
pub fn observations(
    tx: &Transaction<'_>,
    run: &str,
    cycle: i64,
) -> PResult<Vec<DemandObservation>> {
    let mut statement = tx.prepare(
        "SELECT seq,json_extract(body,'$.data.call.arguments.query'),substr(json_extract(body,'$.data.output.content.text'),1,512),
         (coalesce(json_extract(body,'$.data.receipt.outcome') IN ('error','cancelled'),0) OR coalesce(json_extract(body,'$.data.output.content.weak_match'),0) OR coalesce(json_extract(body,'$.data.output.content.new_urls')=0,0) OR coalesce(json_array_length(body,'$.data.output.content.results')=0,0) OR coalesce(json_extract(body,'$.data.output.content.needs_render'),0))
         FROM events WHERE subject=?1 AND kind='execution.tool_completed' AND seq>max(?2,coalesce((SELECT max(json_extract(body,'$.cursor')) FROM events WHERE subject=?1 AND kind='research.demand'),0))
         AND json_extract(body,'$.data.call.name') IN ('web.search','web.read','browser') AND json_type(body,'$.data.receipt')='object' AND json_type(body,'$.data.output.content')='object' ORDER BY seq",
    )?;
    statement
        .query_map(params![run, cycle], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
        })?
        .collect::<Result<Vec<_>, _>>()
        .map_err(Into::into)
}

pub fn crowd_count(tx: &Transaction<'_>, root: &str) -> PResult<usize> {
    Ok(tx.query_row("SELECT count(*) FROM board_tasks WHERE root_id=? AND state IN ('running','waiting','pending','staged')", [root], |row| row.get(0))?)
}

pub fn insert_assist_offer(
    tx: &Transaction<'_>,
    root: &str,
    cycle: i64,
    key: &str,
    run: &str,
) -> PResult<bool> {
    Ok(tx.execute(
        "INSERT OR IGNORE INTO board_assists(root_id,cycle,gap_key,offered_by) VALUES(?,?,?,?)",
        params![root, cycle, key, run],
    )? == 1)
}

pub type ProbeObservation = (
    i64,
    Option<String>,
    Option<String>,
    bool,
    Option<String>,
    Option<bool>,
    String,
);
pub fn probe_observations(
    tx: &Transaction<'_>,
    run: &str,
    cycle: i64,
) -> PResult<Vec<ProbeObservation>> {
    let mut statement = tx.prepare(
        "SELECT seq,json_extract(body,'$.data.call.arguments.query'),json_extract(body,'$.data.call.arguments.url'),
         (coalesce(json_extract(body,'$.data.receipt.outcome') IN ('error','cancelled'),0) OR coalesce(json_extract(body,'$.data.output.content.weak_match'),0) OR coalesce(json_extract(body,'$.data.output.content.new_urls')=0,0) OR coalesce(json_array_length(body,'$.data.output.content.results')=0,0) OR coalesce(json_extract(body,'$.data.output.content.needs_render'),0)),
         (SELECT json_group_array(json_extract(value,'$.url')) FROM json_each(body,'$.data.output.content.results') WHERE type='object' AND key<20),
         length(trim(json_extract(body,'$.data.output.content.text')))>0,json_extract(body,'$.data.call.name')
         FROM events WHERE subject=? AND kind='execution.tool_completed' AND seq>? AND json_extract(body,'$.data.call.name') IN ('web.search','web.read','ant3.delivery.submit') AND json_type(body,'$.data.receipt')='object' AND json_type(body,'$.data.output.content')='object' ORDER BY seq DESC LIMIT 32",
    )?;
    statement
        .query_map(params![run, cycle], |row| {
            Ok((
                row.get(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
                row.get(5)?,
                row.get(6)?,
            ))
        })?
        .collect::<Result<Vec<_>, _>>()
        .map_err(Into::into)
}

pub fn task_instructions(tx: &Transaction<'_>, root: &str) -> PResult<String> {
    Ok(tx.query_row(
        "SELECT instructions FROM board_tasks WHERE id=?",
        [root],
        |row| row.get(0),
    )?)
}

pub fn delete_probe(tx: &Transaction<'_>, root: &str) -> PResult<()> {
    tx.execute("DELETE FROM board_probes WHERE root_id=?", [root])?;
    Ok(())
}

pub fn upsert_probe(
    tx: &Transaction<'_>,
    root: &str,
    cycle: i64,
    key: &str,
    objective: &str,
    run: &str,
    receipt: i64,
) -> PResult<bool> {
    if tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM board_opportunities WHERE root_id=?1 AND cycle=?2 AND gap_key=?3)",
        params![root, cycle, key],
        |row| row.get::<_, bool>(0),
    )? {
        return Ok(false);
    }
    Ok(tx.execute(
        "INSERT INTO board_probes(root_id,cycle,gap_key,objective,offered_by,receipt) VALUES(?,?,?,?,?,?) ON CONFLICT(root_id) DO UPDATE SET cycle=excluded.cycle,gap_key=excluded.gap_key,objective=excluded.objective,offered_by=excluded.offered_by,receipt=excluded.receipt WHERE offered_by!=excluded.offered_by OR cycle!=excluded.cycle OR gap_key!=excluded.gap_key OR receipt<excluded.receipt",
        params![root,cycle,key,objective,run,receipt],
    )? != 0)
}

pub struct DemandTraceWrite {
    pub root: String,
    pub key: String,
    pub kind: String,
    pub amount: f64,
    pub strength: f64,
    pub reason: String,
    pub source_run: Option<String>,
}

pub struct DemandAssistOffer {
    pub cycle: i64,
    pub key: String,
    pub run: String,
    pub signal: serde_json::Value,
}

pub struct DemandProbePublication {
    pub cycle: i64,
    pub key: String,
    pub objective: String,
    pub run: String,
    pub receipt: i64,
}

pub struct DemandSweepCommand {
    pub root: String,
    pub run: String,
    pub traces: Vec<DemandTraceWrite>,
    pub offers: Vec<DemandAssistOffer>,
    pub probe: Option<DemandProbePublication>,
    pub event_kind: String,
    pub event_body: serde_json::Value,
    pub at: i64,
}

pub struct DemandSweepResult {
    pub probe_published: bool,
    pub offered_keys: Vec<String>,
}

fn apply_sweep(tx: &Transaction<'_>, command: &DemandSweepCommand) -> PResult<DemandSweepResult> {
    if let Some(probe) = &command.probe
        && !upsert_probe(
            tx,
            &command.root,
            probe.cycle,
            &probe.key,
            &probe.objective,
            &probe.run,
            probe.receipt,
        )?
    {
        return Ok(DemandSweepResult {
            probe_published: false,
            offered_keys: Vec::new(),
        });
    }
    for trace in &command.traces {
        let inserted = crate::repositories::events::append_ledger_tx(
            tx,
            "board.trace_deposited",
            &trace.root,
            trace.source_run.as_deref(),
            &serde_json::json!({
                "key": trace.key,
                "kind": trace.kind,
                "amount": trace.amount,
                "strength": trace.strength,
                "reason": trace.reason,
                "source_run_id": trace.source_run,
            }),
            command.at,
        )?;
        if inserted {
            crate::repositories::traces::upsert(
                tx,
                &trace.root,
                &trace.key,
                &trace.kind,
                trace.strength,
                command.at,
            )?;
        }
    }
    let mut offered_keys = Vec::new();
    for offer in &command.offers {
        if insert_assist_offer(tx, &command.root, offer.cycle, &offer.key, &offer.run)? {
            crate::repositories::board_workshop::signal_tx(
                tx,
                &command.root,
                &offer.run,
                "offered",
                &offer.signal,
                command.at,
            )?;
            offered_keys.push(offer.key.clone());
        }
    }
    let mut event_body = command.event_body.clone();
    if command.probe.is_none() {
        event_body["offers"] = serde_json::json!(offered_keys.len());
    }
    crate::repositories::events::append_tx(
        tx,
        &command.event_kind,
        &command.run,
        &event_body,
        command.at,
    )?;
    Ok(DemandSweepResult {
        probe_published: command.probe.is_some(),
        offered_keys,
    })
}

impl crate::Database {
    pub fn apply_demand_sweep(&self, command: DemandSweepCommand) -> PResult<DemandSweepResult> {
        self.immediate_transaction(|tx| apply_sweep(tx, &command))
    }

    pub fn demand_active_root(&self, run: &str) -> PResult<Option<String>> {
        self.transaction(|tx| active_root_for_run(tx, run))
    }

    pub fn demand_observations(&self, run: &str, cycle: i64) -> PResult<Vec<DemandObservation>> {
        self.transaction(|tx| observations(tx, run, cycle))
    }

    pub fn demand_crowd_count(&self, root: &str) -> PResult<usize> {
        self.transaction(|tx| crowd_count(tx, root))
    }

    pub fn demand_insert_assist_offer(
        &self,
        root: &str,
        cycle: i64,
        key: &str,
        run: &str,
    ) -> PResult<bool> {
        self.immediate_transaction(|tx| insert_assist_offer(tx, root, cycle, key, run))
    }

    pub fn demand_probe_observations(
        &self,
        run: &str,
        cycle: i64,
    ) -> PResult<Vec<ProbeObservation>> {
        self.transaction(|tx| probe_observations(tx, run, cycle))
    }

    pub fn demand_task_instructions(&self, root: &str) -> PResult<String> {
        self.transaction(|tx| task_instructions(tx, root))
    }

    pub fn demand_delete_probe(&self, root: &str) -> PResult<()> {
        self.immediate_transaction(|tx| delete_probe(tx, root))
    }

    pub fn demand_upsert_probe(
        &self,
        root: &str,
        cycle: i64,
        key: &str,
        objective: &str,
        run: &str,
        receipt: i64,
    ) -> PResult<bool> {
        self.immediate_transaction(|tx| upsert_probe(tx, root, cycle, key, objective, run, receipt))
    }
}

pub fn probe_objective(
    tx: &Transaction<'_>,
    root: &str,
    cycle: i64,
    key: &str,
    run: &str,
) -> PResult<Option<String>> {
    Ok(tx.query_row("SELECT objective FROM board_probes WHERE root_id=? AND cycle=? AND gap_key=? AND offered_by=?", params![root,cycle,key,run], |row| row.get(0)).optional()?)
}

pub struct RecruitContext {
    pub root: String,
    pub cycle: i64,
    pub areas: Vec<(String, String, String, String)>,
    pub assists: Vec<(String, String, Option<String>)>,
    pub opportunity_count: usize,
    pub probe_objective: Option<String>,
    pub trace: Option<(f64, i64)>,
    pub crowd: usize,
    pub available_energy: i64,
    pub average_energy: Option<i64>,
    pub pending_tasks: i64,
}

impl crate::Database {
    pub fn demand_recruit_context(
        &self,
        run: &str,
        gap: &str,
        trail: &str,
    ) -> PResult<RecruitContext> {
        self.transaction(|tx| {
            let root = active_root_for_run(tx, run)?
                .ok_or_else(|| crate::fault(403, "board_claim_required"))?;
            let cycle = crate::repositories::board_workshop::cycle(tx, &root)?;
            let areas = crate::repositories::coverage::view_rows(tx, &root, cycle)?;
            let assists = crate::repositories::coverage::assist_rows(tx, &root, cycle)?;
            let opportunity_count =
                crate::repositories::board_workshop::gaps(tx, &root, cycle)?.len();
            let probe_objective = probe_objective(tx, &root, cycle, gap, run)?;
            let trace = crate::repositories::traces::view(tx, &root, trail)?
                .map(|(_, strength, _, _, updated_at)| (strength, updated_at));
            let (budget, reserved, spent, refunded) =
                crate::repositories::energy::balance(tx, &root)?;
            let (average_energy, pending_tasks) =
                crate::repositories::energy::split_usage(tx, &root)?;
            let crowd = crowd_count(tx, &root)?;
            Ok(RecruitContext {
                root,
                cycle,
                areas,
                assists,
                opportunity_count,
                probe_objective,
                trace,
                crowd,
                available_energy: budget + refunded - spent - reserved,
                average_energy,
                pending_tasks,
            })
        })
    }
}
