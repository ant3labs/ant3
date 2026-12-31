//! Storage-owned audit verification persistence and read models.
use crate::{PResult, error::fault};
use rusqlite::{OptionalExtension, Transaction, params};
use serde_json::Value;

pub fn detail(tx: &Transaction<'_>, id: &str) -> PResult<Value> {
    let row: String = tx.query_row(
        "SELECT json_object('id',id,'task_id',task_id,'review_level',(SELECT review_level FROM board_tasks WHERE id=board_verifications.task_id AND verification IS NULL),'attempt',attempt,'state',state,'preset_name',preset_name,'preset_version',preset_version,'max_auto_reworks',max_auto_reworks,'evidence_digest',evidence_digest,'acceptance',acceptance,'fleet_id',fleet_id,'instance_id',instance_id,'run_id',run_id,'verdict',json(verdict),'auto_rework',auto_rework,'error',error,'created_at',created_at,'finished_at',finished_at,'expires_at',expires_at) FROM board_verifications WHERE id=?",
        [id], |row| row.get(0),
    ).optional()?.ok_or_else(|| fault(404, "board_verification_not_found"))?;
    Ok(serde_json::from_str(&row)?)
}

pub fn ids_for_task(tx: &Transaction<'_>, task: &str) -> PResult<Vec<String>> {
    let mut statement =
        tx.prepare("SELECT id FROM board_verifications WHERE task_id=? ORDER BY attempt")?;
    statement
        .query_map([task], |row| row.get(0))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(Into::into)
}

pub fn turn_counts(tx: &Transaction<'_>, task: &str, start: i64) -> PResult<(i64, i64)> {
    Ok(tx.query_row(
        "SELECT count(*),coalesce(sum(v.auto_rework),0) FROM board_verifications v
         WHERE v.task_id=?1 AND (?2=0 OR v.id IN (SELECT json_extract(body,'$.id') FROM events WHERE subject=?1 AND kind='board.audit_requested' AND seq>?2))",
        params![task, start], |row| Ok((row.get(0)?, row.get(1)?)),
    )?)
}

pub fn next_attempt(tx: &Transaction<'_>, task: &str) -> PResult<i64> {
    Ok(tx.query_row(
        "SELECT count(*)+1 FROM board_verifications WHERE task_id=?",
        [task],
        |row| row.get(0),
    )?)
}

pub struct VerificationInsert<'a> {
    pub id: &'a str,
    pub task: &'a str,
    pub attempt: i64,
    pub preset_name: &'a str,
    pub preset_version: &'a str,
    pub max_auto_reworks: usize,
    pub evidence: &'a str,
    pub digest: &'a str,
    pub acceptance: &'a str,
    pub created_at: i64,
    pub expires_at: i64,
}

pub(super) fn start_audit(tx: &Transaction<'_>, command: AuditStartCommand) -> PResult<()> {
    insert_verification(
        tx,
        VerificationInsert {
            id: &command.id,
            task: &command.task,
            attempt: command.attempt,
            preset_name: &command.preset_name,
            preset_version: &command.preset_version,
            max_auto_reworks: command.max_auto_reworks,
            evidence: &command.evidence,
            digest: &command.digest,
            acceptance: &command.acceptance,
            created_at: command.created_at,
            expires_at: command.expires_at,
        },
    )?;
    crate::repositories::events::append_tx(
        tx,
        "board.audit_requested",
        &command.task,
        &serde_json::json!({"id":command.id,"attempt":command.attempt,"source_run_id":serde_json::from_str::<Value>(&command.evidence).ok().and_then(|value| value["source_run_id"].clone().as_str().map(str::to_owned))}),
        command.created_at,
    )?;
    if let Some((code, reason)) = command.unavailable {
        set_verdict(
            tx,
            &command.id,
            &serde_json::json!({"status":"unknown","reason":reason}),
        )?;
        settle_verification(
            tx,
            &command.id,
            "inconclusive",
            Some(&code),
            command.created_at,
        )?;
    }
    Ok(())
}

pub struct AuditStartCommand {
    pub id: String,
    pub task: String,
    pub attempt: i64,
    pub preset_name: String,
    pub preset_version: String,
    pub max_auto_reworks: usize,
    pub evidence: String,
    pub digest: String,
    pub acceptance: String,
    pub created_at: i64,
    pub expires_at: i64,
    pub unavailable: Option<(String, String)>,
}

pub struct AuditSettleCommand {
    pub id: String,
    pub task_id: String,
    pub state: String,
    pub error: Option<String>,
    pub fleet_id: Option<String>,
    pub instance_id: Option<String>,
}

pub struct AuditDispatchCommand {
    pub run: String,
    pub instance: String,
    pub input: String,
    pub verification: String,
    pub task_id: String,
    pub root: String,
}

pub struct AuditTraceWrite {
    pub root: String,
    pub key: String,
    pub kind: String,
    pub amount: f64,
    pub strength: f64,
    pub reason: String,
    pub run: String,
}

pub struct AuditVerdictCommand {
    pub id: String,
    pub task_id: String,
    pub task_run: String,
    pub audit_run: Option<String>,
    pub state: String,
    pub error: Option<String>,
    pub decision: Option<String>,
    pub feedback: Option<String>,
    pub result: Value,
    pub author: String,
    pub reset_rework: bool,
    pub auto_rework: bool,
    pub refund_root: Option<String>,
    pub refund_amount: i64,
    pub trace: Option<AuditTraceWrite>,
}

pub fn insert_verification(tx: &Transaction<'_>, input: VerificationInsert<'_>) -> PResult<()> {
    tx.execute(
        "INSERT INTO board_verifications(id,task_id,attempt,state,preset_name,preset_version,max_auto_reworks,evidence,evidence_digest,acceptance,created_at,expires_at) VALUES(?,?,?,'pending',?,?,?,?,?,?,?,?)",
        params![input.id, input.task, input.attempt, input.preset_name, input.preset_version, input.max_auto_reworks, input.evidence, input.digest, input.acceptance, input.created_at, input.expires_at],
    )?;
    Ok(())
}

pub fn set_verdict(tx: &Transaction<'_>, id: &str, verdict: &Value) -> PResult<()> {
    tx.execute(
        "UPDATE board_verifications SET verdict=? WHERE id=?",
        params![verdict.to_string(), id],
    )?;
    Ok(())
}

pub fn pending_ids(tx: &Transaction<'_>) -> PResult<Vec<String>> {
    let mut statement = tx.prepare(
        "SELECT id FROM board_verifications WHERE state='pending' AND expires_at<=? ORDER BY expires_at,id LIMIT 32",
    )?;
    statement
        .query_map([crate::now()], |row| row.get(0))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(Into::into)
}

pub fn active_ids(tx: &Transaction<'_>) -> PResult<Vec<String>> {
    let mut statement = tx.prepare("SELECT id FROM board_verifications WHERE state IN ('pending','running') ORDER BY created_at,rowid")?;
    statement
        .query_map([], |row| row.get(0))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(Into::into)
}

pub fn source_digest(tx: &Transaction<'_>, id: &str) -> PResult<Option<String>> {
    Ok(tx.query_row(
        "SELECT json_extract(evidence,'$.source_digest') FROM board_verifications WHERE id=?",
        [id],
        |row| row.get(0),
    )?)
}

pub fn authorized_run(tx: &Transaction<'_>, run: &str) -> PResult<Option<String>> {
    Ok(tx
        .query_row(
            "SELECT id FROM board_verifications WHERE run_id=? AND state='running'",
            [run],
            |row| row.get(0),
        )
        .optional()?)
}

pub fn read_ranges(tx: &Transaction<'_>, verification: &str) -> PResult<Vec<(usize, usize)>> {
    let stored: String = tx.query_row(
        "SELECT coalesce(read_ranges,json_extract(evidence,'$.read_ranges'),'[]') FROM board_verifications WHERE id=?",
        [verification], |row| row.get(0),
    )?;
    Ok(serde_json::from_str(&stored)?)
}

pub fn verification_total(tx: &Transaction<'_>, verification: &str) -> PResult<usize> {
    Ok(tx.query_row(
        "SELECT coalesce(json_array_length(read_ranges),json_array_length(json_extract(evidence,'$.read_ranges')),0) FROM board_verifications WHERE id=?",
        [verification], |row| row.get(0),
    )?)
}

pub fn set_rework_reset(tx: &Transaction<'_>, task: &str) -> PResult<()> {
    tx.execute(
        "UPDATE board_tasks SET rework_chain=0,rework_not_before=NULL WHERE id=?",
        [task],
    )?;
    Ok(())
}

pub fn fleet_member(tx: &Transaction<'_>, fleet: &str) -> PResult<Option<(String, String)>> {
    Ok(tx.query_row(
        "SELECT i.id,i.state FROM fleet_slots s JOIN instances i ON i.id=s.instance_id WHERE s.fleet_id=?",
        [fleet], |row| Ok((row.get(0)?, row.get(1)?)),
    ).optional()?)
}

pub fn fleet_terminal(tx: &Transaction<'_>, fleet: &str) -> PResult<bool> {
    Ok(tx.query_row(
        "SELECT state IN ('draining','terminated','completed') FROM fleets WHERE id=?",
        [fleet],
        |row| row.get(0),
    )?)
}

pub fn instance_used(tx: &Transaction<'_>, instance: &str) -> PResult<bool> {
    Ok(tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM runs WHERE instance_id=?)",
        [instance],
        |row| row.get(0),
    )?)
}

pub fn dispatch_run(
    tx: &Transaction<'_>,
    run: &str,
    instance: &str,
    input: &str,
    verification: &str,
    at: i64,
) -> PResult<()> {
    if let Ok((preset_name, preset_version)) = tx.query_row(
        "SELECT preset_name, preset_version FROM instances WHERE id=?1",
        [instance],
        |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
    ) {
        let _ = crate::repositories::ants::acquire_ant_for_instance_tx(
            tx,
            instance,
            &preset_name,
            &preset_version,
            at,
            true,
        );
    }
    tx.execute(
        "INSERT INTO runs(id,instance_id,state,input,created_at) VALUES(?,?,'queued',?,?)",
        params![run, instance, input, at],
    )?;
    tx.execute("UPDATE instances SET state='busy' WHERE id=?", [instance])?;
    tx.execute(
        "UPDATE board_verifications SET instance_id=?,run_id=?,state='running' WHERE id=?",
        params![instance, run, verification],
    )?;
    Ok(())
}

pub fn run_state_cancel(tx: &Transaction<'_>, run: &str) -> PResult<(String, bool)> {
    Ok(tx.query_row(
        "SELECT state,cancel_requested FROM runs WHERE id=?",
        [run],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?)
}

pub struct FrozenUpdate {
    pub text: String,
    pub question_id: Option<String>,
    pub prompt: Option<String>,
    pub resumed: bool,
}

pub fn frozen_updates(
    tx: &Transaction<'_>,
    root: &str,
    run: &str,
    previous_input: i64,
) -> PResult<Vec<FrozenUpdate>> {
    let mut statement = tx.prepare(
        "SELECT i.text, i.question_id, json_extract(q.body,'$.prompt'),
           EXISTS(SELECT 1 FROM events r WHERE r.subject=i.run_id AND r.kind='run.resumed' AND r.seq>q.seq AND r.at>=i.created_at)
         FROM task_inputs i LEFT JOIN events q ON q.subject=i.run_id AND q.kind='run.question'
           AND json_extract(q.body,'$.id')=i.question_id
         WHERE i.root_id=?1 AND i.seq>?3 AND (i.run_id IS NULL OR i.run_id=?2
         OR (i.question_id IS NOT NULL AND i.run_id IN (SELECT id FROM runs WHERE review_task_id=?1
            UNION SELECT json_extract(body,'$.previous_run_id') FROM events WHERE subject=?1 AND kind='board.task_requeued'
            UNION SELECT json_extract(body,'$.source_run_id') FROM events WHERE subject=?1 AND kind='board.task_transferred')))
         ORDER BY i.seq DESC LIMIT 33",
    )?;
    statement
        .query_map(params![root, run, previous_input], |row| {
            Ok(FrozenUpdate {
                text: row.get(0)?,
                question_id: row.get(1)?,
                prompt: row.get(2)?,
                resumed: row.get(3)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()
        .map_err(Into::into)
}

pub struct FrozenChild {
    pub id: String,
    pub title: String,
    pub split_run_id: Option<String>,
    pub run_id: Option<String>,
    pub state: String,
    pub created_at: i64,
    pub started_at: Option<i64>,
    pub finished_at: Option<i64>,
    pub report: Option<String>,
    pub agent_id: Option<String>,
    pub expected_source: Option<String>,
    pub source_label: Option<String>,
    pub execution_worker: Option<String>,
    pub generation: Option<i64>,
    pub runtime_sample: Option<String>,
    pub task_ids: Option<String>,
    pub planner_agent_id: Option<String>,
    pub local_source: Option<String>,
}

pub fn frozen_children(
    tx: &Transaction<'_>,
    parent: &str,
    created_at: i64,
) -> PResult<Vec<FrozenChild>> {
    let mut statement = tx.prepare(
        "SELECT b.id,b.title,b.source_run_id,b.run_id,b.state,b.created_at,r.started_at,r.finished_at,b.result,
                coalesce(i.agent_id,b.instance_id),src.worker_id,src.label,l.worker_id,l.generation,
                json_extract(p.report,'$.runtime_sample'),json_extract(p.report,'$.observation_plan.task_ids'),
                coalesce(pi.agent_id,p.instance_id),json_extract(p.report,'$.observation_plan.local_source')
         FROM board_tasks b LEFT JOIN runs r ON r.id=b.run_id
         LEFT JOIN swarm_incarnations i ON i.instance_id=b.instance_id
         LEFT JOIN board_evidence_sources src ON src.task_id=b.id
         LEFT JOIN run_leases l ON l.run_id=r.id
         LEFT JOIN runs p ON p.id=b.source_run_id
         LEFT JOIN swarm_incarnations pi ON pi.instance_id=p.instance_id
         WHERE b.parent_id=? AND b.created_at>=?
         ORDER BY b.created_at DESC,b.id LIMIT 65",
    )?;
    statement
        .query_map(params![parent, created_at], |row| {
            Ok(FrozenChild {
                id: row.get(0)?,
                title: row.get(1)?,
                split_run_id: row.get(2)?,
                run_id: row.get(3)?,
                state: row.get(4)?,
                created_at: row.get(5)?,
                started_at: row.get(6)?,
                finished_at: row.get(7)?,
                report: row.get(8)?,
                agent_id: row.get(9)?,
                expected_source: row.get(10)?,
                source_label: row.get(11)?,
                execution_worker: row.get(12)?,
                generation: row.get(13)?,
                runtime_sample: row.get(14)?,
                task_ids: row.get(15)?,
                planner_agent_id: row.get(16)?,
                local_source: row.get(17)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()
        .map_err(Into::into)
}

pub fn artifact_content(
    tx: &Transaction<'_>,
    id: &str,
    max_bytes: usize,
) -> PResult<Option<String>> {
    Ok(tx
        .query_row(
            "SELECT content FROM workspace_artifacts WHERE id=? AND kind!='binary' AND bytes<=?",
            params![id, max_bytes],
            |row| row.get(0),
        )
        .optional()?)
}

pub fn previous_evidence(tx: &Transaction<'_>, task: &str) -> PResult<Option<String>> {
    Ok(tx
        .query_row(
            "SELECT evidence FROM board_verifications WHERE task_id=? ORDER BY attempt DESC LIMIT 1",
            [task],
            |row| row.get(0),
        )
        .optional()?)
}

pub fn settle_verification(
    tx: &Transaction<'_>,
    id: &str,
    state: &str,
    error: Option<&str>,
    finished_at: i64,
) -> PResult<bool> {
    Ok(tx.execute(
        "UPDATE board_verifications SET state=?,error=?,finished_at=? WHERE id=? AND state IN ('pending','running')",
        params![state, error, finished_at, id],
    )? > 0)
}

pub fn deferred_producer(
    tx: &Transaction<'_>,
    verification: &str,
) -> PResult<Option<(String, String)>> {
    Ok(tx
        .query_row(
            "SELECT i.preset_name,i.preset_version FROM board_verifications v
             JOIN runs r ON r.id=json_extract(v.evidence,'$.source_run_id')
             JOIN instances i ON i.id=r.instance_id
             WHERE v.id=? AND json_extract(v.evidence,'$.deferred_experience')=1",
            [verification],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?)
}

pub fn complete_fleet_if_active(tx: &Transaction<'_>, fleet: &str) -> PResult<()> {
    tx.execute(
        "UPDATE fleets SET state='completed' WHERE id=? AND state='active'",
        [fleet],
    )?;
    Ok(())
}

pub fn cancel_running_or_queued_run(tx: &Transaction<'_>, run: &str, at: i64) -> PResult<()> {
    tx.execute(
        "UPDATE runs SET cancel_requested=1 WHERE id=? AND state='running'",
        [run],
    )?;
    tx.execute(
        "UPDATE runs SET state='cancelled',cancel_requested=1,finished_at=? WHERE id=? AND state='queued'",
        params![at, run],
    )?;
    Ok(())
}

pub fn assign_fleet(tx: &Transaction<'_>, verification: &str, fleet: &str) -> PResult<()> {
    tx.execute(
        "UPDATE board_verifications SET fleet_id=? WHERE id=?",
        params![fleet, verification],
    )?;
    Ok(())
}

pub fn reset_task_for_rework(tx: &Transaction<'_>, task: &str) -> PResult<()> {
    tx.execute(
        "UPDATE board_tasks SET state='pending',route_state='unassigned',instance_id=NULL,run_id=NULL,result=NULL,finished_at=NULL,error=NULL WHERE id=?",
        [task],
    )?;
    Ok(())
}

pub fn mark_auto_rework(tx: &Transaction<'_>, verification: &str) -> PResult<()> {
    tx.execute(
        "UPDATE board_verifications SET auto_rework=1 WHERE id=?",
        [verification],
    )?;
    Ok(())
}

pub fn verification_id_for_run(tx: &Transaction<'_>, run: &str) -> PResult<Option<String>> {
    Ok(tx
        .query_row(
            "SELECT id FROM board_verifications WHERE run_id=?",
            [run],
            |row| row.get(0),
        )
        .optional()?)
}

pub fn task_exists(tx: &Transaction<'_>, task: &str) -> PResult<bool> {
    Ok(tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM board_tasks WHERE id=?)",
        [task],
        |row| row.get(0),
    )?)
}

impl crate::Database {
    pub fn audit_evidence(&self, verification: &str) -> PResult<String> {
        self.transaction(|tx| evidence(tx, verification))
    }

    pub fn apply_audit_verdict(&self, command: AuditVerdictCommand) -> PResult<bool> {
        self.immediate_transaction(|tx| {
            let Some((fleet_id, instance_id)): Option<(Option<String>, Option<String>)> = tx
                .query_row(
                    "SELECT fleet_id,instance_id FROM board_verifications WHERE id=?",
                    [&command.id],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?
            else {
                return Ok(false);
            };
            let changed = settle_verification(
                tx,
                &command.id,
                &command.state,
                command.error.as_deref(),
                crate::now(),
            )?;
            if !changed {
                return Ok(false);
            }
            if let Some(decision) = &command.decision {
                crate::repositories::board_transitions::record_review(
                    tx,
                    crate::repositories::board_transitions::ReviewRecord {
                        task: &command.task_id,
                        run: &command.task_run,
                        decision,
                        feedback: command.feedback.as_deref().unwrap_or_default(),
                        result: &command.result,
                        author: &command.author,
                        at: crate::now(),
                    },
                )?;
                crate::repositories::events::append_tx(
                    tx,
                    "board.task_reviewed",
                    &command.task_id,
                    &serde_json::json!({"run_id":command.task_run,"decision":decision,"feedback":command.feedback,"author_kind":command.author,"audit_id":command.id}),
                    crate::now(),
                )?;
            }
            if command.reset_rework {
                set_rework_reset(tx, &command.task_id)?;
            }
            if command.auto_rework {
                reset_task_for_rework(tx, &command.task_id)?;
                mark_auto_rework(tx, &command.id)?;
            }
            if let Some(root) = &command.refund_root {
                crate::repositories::energy::add_refunded(tx, root, command.refund_amount)?;
                let (budget, reserved, spent, refunded) = crate::repositories::energy::balance(tx, root)?;
                if !crate::repositories::events::append_ledger_tx(
                    tx,
                    "board.energy_posted",
                    root,
                    command.audit_run.as_deref(),
                    &serde_json::json!({"run_id":command.audit_run,"kind":"accept_refund","amount":command.refund_amount,"available":budget + refunded - spent - reserved}),
                    crate::now(),
                )? {
                    return Err(crate::fault(409, "energy_already_settled"));
                }
            }
            if let Some(trace) = &command.trace
                && crate::repositories::events::append_ledger_tx(
                    tx,
                    "board.trace_deposited",
                    &trace.root,
                    Some(&trace.run),
                    &serde_json::json!({"key":trace.key,"kind":trace.kind,"amount":trace.amount,"strength":trace.strength,"reason":trace.reason,"source_run_id":trace.run}),
                    crate::now(),
                )?
            {
                crate::repositories::traces::upsert(
                    tx,
                    &trace.root,
                    &trace.key,
                    &trace.kind,
                    trace.strength,
                    crate::now(),
                )?;
            }
            if matches!(command.state.as_str(), "passed" | "changes-requested")
                && let Some((name, version)) = deferred_producer(tx, &command.id)?
            {
                let success = (command.state == "passed") as i64;
                crate::repositories::experience::record(
                    tx,
                    &name,
                    &version,
                    success,
                    1 - success,
                    0,
                )?;
            }
            if let Some(fleet) = fleet_id.as_deref() {
                complete_fleet_if_active(tx, fleet)?;
            }
            if let Some(instance) = instance_id.as_deref() {
                crate::repositories::lifecycle::drain_tx(tx, instance, false, crate::now())?;
            }
            crate::repositories::events::append_tx(
                tx,
                "board.audit_settled",
                &command.task_id,
                &serde_json::json!({
                    "id": command.id,
                    "state": command.state,
                    "error": command.error,
                }),
                crate::now(),
            )?;
            Ok(true)
        })
    }

    pub fn audit_assign_fleet(&self, verification: &str, fleet: &str) -> PResult<()> {
        self.immediate_transaction(|tx| assign_fleet(tx, verification, fleet))
    }

    pub fn audit_fleet_member(&self, fleet: &str) -> PResult<Option<(String, String)>> {
        self.transaction(|tx| fleet_member(tx, fleet))
    }

    pub fn audit_fleet_terminal(&self, fleet: &str) -> PResult<bool> {
        self.transaction(|tx| fleet_terminal(tx, fleet))
    }

    pub fn audit_instance_used(&self, instance: &str) -> PResult<bool> {
        self.transaction(|tx| instance_used(tx, instance))
    }

    pub fn dispatch_audit(&self, command: AuditDispatchCommand) -> PResult<()> {
        self.immediate_transaction(|tx| {
            let (budget, reserved, spent, refunded) = crate::repositories::energy::balance(
                tx,
                &command.root,
            )?;
            if budget + refunded - spent - reserved <= 0 {
                return Err(crate::fault(409, "energy_exhausted"));
            }
            dispatch_run(
                tx,
                &command.run,
                &command.instance,
                &command.input,
                &command.verification,
                crate::now(),
            )?;
            crate::repositories::events::append_tx(
                tx,
                "board.audit_dispatched",
                &command.task_id,
                &serde_json::json!({"id":command.verification,"run_id":command.run,"instance_id":command.instance}),
                crate::now(),
            )?;
            crate::repositories::events::append_tx(
                tx,
                "run.queued",
                &command.run,
                &serde_json::json!({"audit_id":command.verification,"instance_id":command.instance}),
                crate::now(),
            )?;
            Ok(())
        })
    }

    pub fn audit_active_details(&self) -> PResult<Vec<Value>> {
        self.transaction(|tx| {
            active_ids(tx)?
                .into_iter()
                .map(|id| detail(tx, &id))
                .collect()
        })
    }

    pub fn audit_detail(&self, id: &str) -> PResult<Value> {
        self.transaction(|tx| detail(tx, id))
    }

    pub fn audit_source_digest(&self, id: &str) -> PResult<Option<String>> {
        self.transaction(|tx| source_digest(tx, id))
    }

    pub fn audit_run_state_cancel(&self, run: &str) -> PResult<(String, bool)> {
        self.transaction(|tx| run_state_cancel(tx, run))
    }

    pub fn audit_cancel_run(&self, run: &str, at: i64) -> PResult<()> {
        self.immediate_transaction(|tx| cancel_running_or_queued_run(tx, run, at))
    }

    pub fn settle_audit(&self, command: AuditSettleCommand) -> PResult<bool> {
        self.immediate_transaction(|tx| {
            let changed = settle_verification(
                tx,
                &command.id,
                &command.state,
                command.error.as_deref(),
                crate::now(),
            )?;
            if !changed {
                return Ok(false);
            }
            if matches!(command.state.as_str(), "passed" | "changes-requested")
                && let Some((name, version)) = deferred_producer(tx, &command.id)?
            {
                let success = (command.state == "passed") as i64;
                crate::repositories::experience::record(
                    tx,
                    &name,
                    &version,
                    success,
                    1 - success,
                    0,
                )?;
            }
            if let Some(fleet) = command.fleet_id.as_deref() {
                complete_fleet_if_active(tx, fleet)?;
            }
            if let Some(instance) = command.instance_id.as_deref() {
                crate::repositories::lifecycle::drain_tx(tx, instance, false, crate::now())?;
            }
            crate::repositories::events::append_tx(
                tx,
                "board.audit_settled",
                &command.task_id,
                &serde_json::json!({"id":command.id,"state":command.state,"error":command.error}),
                crate::now(),
            )?;
            Ok(true)
        })
    }

    pub fn audit_reviewer_exists(&self, name: &str, version: &str) -> PResult<bool> {
        self.transaction(|tx| super::board_transitions::reviewer_exists(tx, name, version))
    }

    pub fn audit_next_attempt(&self, task: &str) -> PResult<i64> {
        self.transaction(|tx| next_attempt(tx, task))
    }

    pub fn audit_turn_count(&self, task: &str) -> PResult<(i64, i64)> {
        self.transaction(|tx| {
            let (start, _, _) = super::conversation::user_turn(tx, task)?;
            turn_counts(tx, task, start)
        })
    }

    pub fn audit_frozen_updates(
        &self,
        root: &str,
        run: &str,
        previous_input: i64,
    ) -> PResult<Vec<FrozenUpdate>> {
        self.transaction(|tx| frozen_updates(tx, root, run, previous_input))
    }

    pub fn audit_frozen_children(&self, task: &str, created_at: i64) -> PResult<Vec<FrozenChild>> {
        self.transaction(|tx| frozen_children(tx, task, created_at))
    }

    pub fn audit_artifact_content(&self, id: &str, limit: usize) -> PResult<Option<String>> {
        self.transaction(|tx| artifact_content(tx, id, limit))
    }

    pub fn audit_previous_evidence(&self, task: &str) -> PResult<Option<String>> {
        self.transaction(|tx| previous_evidence(tx, task))
    }

    pub fn audit_prior_verdict(&self, run: &str) -> PResult<Option<(String, String)>> {
        self.transaction(|tx| prior_verdict(tx, run))
    }

    pub fn audit_submission_context(&self, run: &str) -> PResult<(Value, String)> {
        self.transaction(|tx| {
            let id = authorized_run(tx, run)?
                .ok_or_else(|| crate::fault(403, "audit_run_not_authorized"))?;
            Ok((detail(tx, &id)?, evidence(tx, &id)?))
        })
    }

    pub fn audit_evidence_complete(&self, run: &str, total: usize) -> PResult<bool> {
        self.transaction(|tx| {
            let id = authorized_run(tx, run)?
                .ok_or_else(|| crate::fault(403, "audit_run_not_authorized"))?;
            let mut end = 0;
            for (from, to) in read_ranges(tx, &id)? {
                if from > end {
                    return Ok(false);
                }
                end = end.max(to);
            }
            Ok(end >= total)
        })
    }

    pub fn submit_audit_verdict(&self, run: &str, verdict: &Value, status: &str) -> PResult<Value> {
        self.immediate_transaction(|tx| {
            if let Some((id, prior)) = prior_verdict(tx, run)? {
                return if serde_json::from_str::<Value>(&prior)? == *verdict {
                    Ok(serde_json::json!({"id":id,"accepted":true,"effective":"after_run_succeeds"}))
                } else {
                    Err(crate::fault(409, "audit_verdict_immutable"))
                };
            }
            let id = authorized_run(tx, run)?
                .ok_or_else(|| crate::fault(403, "audit_run_not_authorized"))?;
            let job = detail(tx, &id)?;
            set_verdict(tx, &id, verdict)?;
            crate::repositories::events::append_tx(
                tx,
                "board.audit_verdict_submitted",
                job["task_id"].as_str().unwrap_or_default(),
                &serde_json::json!({"id":id,"run_id":run,"status":status}),
                crate::now(),
            )?;
            Ok(serde_json::json!({"id":id,"accepted":true,"effective":"after_run_succeeds"}))
        })
    }

    pub fn audit_evidence_page(&self, run: &str, offset: usize, limit: usize) -> PResult<Value> {
        self.immediate_transaction(|tx| {
            let id = authorized_run(tx, run)?
                .ok_or_else(|| crate::fault(403, "audit_run_not_authorized"))?;
            let job = detail(tx, &id)?;
            let body = evidence(tx, &id)?;
            let total = body.chars().count();
            if offset > total {
                return Err(crate::fault(400, "invalid_evidence_range"));
            }
            let content: String = body.chars().skip(offset).take(limit).collect();
            let end = offset + content.chars().count();
            if offset < end {
                let mut ranges = read_ranges(tx, &id)?;
                ranges.push((offset, end));
                ranges.sort_unstable();
                let mut merged: Vec<(usize, usize)> = Vec::new();
                for (start, end) in ranges {
                    if let Some(last) = merged.last_mut().filter(|last| last.1 >= start) {
                        last.1 = last.1.max(end);
                    } else {
                        merged.push((start, end));
                    }
                }
                set_read_ranges(tx, &id, &serde_json::to_string(&merged)?)?;
            }
            Ok(serde_json::json!({
                "audit_id":job["id"],
                "digest":job["evidence_digest"],
                "offset":offset,
                "next_offset":end,
                "total_characters":total,
                "complete":end==total,
                "content":content,
                "untrusted_evidence":true,
            }))
        })
    }

    pub fn audit_job(&self, run: &str) -> PResult<Option<Value>> {
        self.transaction(|tx| {
            let Some(id) = verification_id_for_run(tx, run)? else {
                return Ok(None);
            };
            Ok(Some(detail(tx, &id)?))
        })
    }

    pub fn audits_for_task(&self, task: &str) -> PResult<Vec<Value>> {
        self.transaction(|tx| {
            if !task_exists(tx, task)? {
                return Err(crate::fault(404, "board_task_not_found"));
            }
            ids_for_task(tx, task)?
                .into_iter()
                .map(|id| detail(tx, &id))
                .collect()
        })
    }
}

pub fn evidence(tx: &Transaction<'_>, verification: &str) -> PResult<String> {
    Ok(tx.query_row(
        "SELECT evidence FROM board_verifications WHERE id=?",
        [verification],
        |row| row.get(0),
    )?)
}

pub fn set_read_ranges(tx: &Transaction<'_>, verification: &str, ranges: &str) -> PResult<()> {
    tx.execute(
        "UPDATE board_verifications SET read_ranges=? WHERE id=?",
        params![ranges, verification],
    )?;
    Ok(())
}

pub fn prior_verdict(tx: &Transaction<'_>, run: &str) -> PResult<Option<(String, String)>> {
    Ok(tx
        .query_row(
            "SELECT id,verdict FROM board_verifications WHERE run_id=? AND verdict IS NOT NULL",
            [run],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?)
}
