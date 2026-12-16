//! Expiring execution ownership for the Run queue.
use super::runs::finish_run;
use crate::{
    domain::*,
    store::{Store, event},
};
use rusqlite::{OptionalExtension, Transaction, params};
use serde_json::{Value, json};
use std::time::Duration;

#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub struct RunLease {
    pub run_id: String,
    worker_id: String,
    generation: i64,
    token: String,
}

pub struct ClaimedRun {
    pub lease: RunLease,
    pub payload: Value,
}

impl Store {
    pub fn claim_run_lease(
        &self,
        worker_id: &str,
        duration: Duration,
    ) -> PResult<Option<ClaimedRun>> {
        self.claim_execution(worker_id, duration, false, 1, false, false)
    }

    pub fn claim_remote_run(
        &self,
        worker_id: &str,
        duration: Duration,
    ) -> PResult<Option<ClaimedRun>> {
        self.claim_execution(worker_id, duration, true, 1, false, false)
    }

    // The authenticated kernel offers execution capacity. Each lease remains
    // bound to the ant and run already selected by this board.
    pub fn claim_workshop_run(
        &self,
        worker_id: &str,
        duration: Duration,
        capacity: usize,
    ) -> PResult<Option<ClaimedRun>> {
        self.claim_execution(
            worker_id,
            duration,
            true,
            capacity.min(crate::limits::WORKERS),
            true,
            false,
        )
    }
    pub fn claim_workspace_run(&self, worker: &str, duration:Duration) -> PResult<Option<ClaimedRun>> {
        self.claim_execution(worker,duration,true,crate::limits::WORKERS,true,true)
    }
    fn claim_execution(
        &self,
        worker_id: &str,
        duration: Duration,
        remote: bool,
        capacity: usize,
        workshop: bool,
        workspace: bool,
    ) -> PResult<Option<ClaimedRun>> {
        if !valid_name(worker_id) {
            return Err(fault(400, "invalid_run_worker"));
        }
        self.board_transaction(|tx| {
            let at = now();
            let expires_at = deadline(at, duration)?;
            recover_leases(tx, at, false)?;
            if remote {
                let busy: bool = tx.query_row(
                    "SELECT count(*)>=? FROM run_leases l JOIN runs r ON r.id=l.run_id
                     WHERE l.worker_id=? AND l.expires_at>? AND r.state='running'",
                    params![capacity,worker_id, at], |row| row.get(0),
                )?;
                if busy {
                    return Ok(None);
                }
                tx.execute("DELETE FROM remote_worker_polls WHERE available_until<=?", [at])?;
            }
            let workspace_poll=format!("workspace:{worker_id}");
            if remote {tx.execute("DELETE FROM remote_worker_polls WHERE worker_id IN (?,?)", params![worker_id,workspace_poll])?;}
            let Some((run_id, mut payload)) = super::runs::claim_for_worker(tx, at, remote, workshop.then_some(worker_id),workspace)? else {
                if remote {
                    tx.execute(
                        "INSERT INTO remote_worker_polls(worker_id,available_until) VALUES(?,?)
                         ON CONFLICT(worker_id) DO UPDATE SET available_until=excluded.available_until",
                        params![if workspace {&workspace_poll} else {worker_id}, at + 4_000],
                    )?;
                }
                return Ok(None);
            };
            if remote {
                tx.execute("DELETE FROM remote_worker_polls WHERE worker_id=?", [worker_id])?;
            }
            if remote {
                let (root,task):(String,String)=tx.query_row("SELECT root_id,task_id FROM board_members WHERE run_id=?",[&run_id],|r| Ok((r.get(0)?,r.get(1)?)))?;
                payload["root_id"]=json!(root);
                payload["task_id"]=json!(task);
                // A wandering ant's ordinary local input only references the board.
                // Hand the remote executor the actual task, never an internal pointer.
                let item=crate::board::task(tx,&task)?;
                payload["required_tools"]=item["required_tools"].clone();
                if item["route_state"]=="self-selected"{
                    payload["input"]=json!(crate::board::task_prompt(&item));
                }
            }
            payload["agent_id"] = json!(tx.query_row(
                "SELECT agent_id FROM swarm_incarnations WHERE instance_id=?",
                [payload["instance_id"].as_str()], |row|row.get::<_,String>(0)
            ).optional()?.unwrap_or_else(|| payload["instance_id"].as_str().unwrap().to_owned()));
            let token = uuid::Uuid::new_v4().simple().to_string();
            let generation = tx.query_row(
                "INSERT INTO run_leases(run_id,worker_id,generation,token,expires_at)
                 VALUES(?,?,1,?,?)
                 ON CONFLICT(run_id) DO UPDATE SET worker_id=excluded.worker_id,
                   generation=run_leases.generation+1, token=excluded.token,
                   expires_at=excluded.expires_at, dispatched=0
                 RETURNING generation",
                params![run_id, worker_id, token, expires_at],
                |row| row.get(0),
            )?;
            event(
                tx,
                "run.claimed",
                &run_id,
                json!({"worker_id":worker_id,"generation":generation,"agent_id":payload["agent_id"],"task_id":payload["task_id"],"remote":remote}),
            )?;
            let lease = RunLease {
                run_id,
                worker_id: worker_id.into(),
                generation,
                token,
            };
            Ok(Some(ClaimedRun { lease, payload }))
        })
    }

    pub fn begin_run_dispatch(&self, lease: &RunLease) -> PResult<()> {
        self.board_transaction(|tx| dispatch(tx, lease))
    }

    pub fn begin_remote_dispatch(&self, lease: &RunLease) -> PResult<()> {
        self.board_transaction(|tx| {
            let (_, dispatched) = lease_owner(tx, lease, now())?;
            if dispatched {
                return Ok(());
            }
            let task: String = tx.query_row(
                "SELECT m.task_id FROM board_members m JOIN board_portable_tasks p ON p.task_id=m.task_id
                 WHERE m.run_id=?",
                [&lease.run_id], |row| row.get(0),
            ).optional()?.ok_or_else(|| fault(403, "run_not_portable"))?;
            dispatch(tx, lease)?;
            crate::board::claim_task(tx, &lease.run_id, &task)?;
            tx.execute(
                "INSERT INTO remote_run_dispatches(run_id,generation) VALUES(?,?) ON CONFLICT(run_id) DO UPDATE SET generation=excluded.generation",
                params![lease.run_id, lease.generation],
            )?;
            Ok(())
        })
    }

    pub fn renew_run_lease(&self, lease: &RunLease, duration: Duration) -> PResult<()> {
        self.board_transaction(|tx| {
            let at = now();
            lease_owner(tx, lease, at)?;
            tx.execute(
                "UPDATE run_leases SET expires_at=? WHERE run_id=?",
                params![deadline(at, duration)?, lease.run_id],
            )?;
            Ok(())
        })
    }

    pub fn finish_run_lease(&self, lease: &RunLease, state: &str, report: Value) -> PResult<()> {
        if !matches!(state, "completed" | "cancelled" | "failed" | "interrupted") {
            return Err(fault(400, "invalid_run_outcome"));
        }
        self.board_transaction(|tx| {
            let (agent, dispatched) = lease_owner(tx, lease, now())?;
            if !dispatched && state != "cancelled" {
                return Err(fault(409, "run_dispatch_required"));
            }
            finish_run(tx, &lease.run_id, &agent, state, report)?;
            release(tx, &lease.run_id)?;
            crate::lifecycle::reconcile(tx)
        })
    }

    pub fn finish_remote_dispatch(
        &self,
        lease: &RunLease,
        state: &str,
        report: Value,
    ) -> PResult<()> {
        if !matches!(state, "completed" | "cancelled" | "failed") {
            return Err(fault(400, "invalid_run_outcome"));
        }
        self.board_transaction(|tx| {
            let key = format!("{}:{}", lease.run_id, lease.generation);
            let fingerprint = json!({"state":state,"report":report}).to_string();
            let saved = tx.query_row(
                "SELECT c.fingerprint FROM commands c JOIN run_leases l ON l.run_id=c.run_id
                 WHERE c.scope='remote.settle' AND c.key=? AND l.worker_id=?
                   AND l.generation=? AND l.token=?",
                params![key, lease.worker_id, lease.generation, lease.token],
                |row| row.get::<_, String>(0),
            ).optional()?;
            if let Some(saved) = saved {
                return if saved == fingerprint { Ok(()) } else { Err(fault(409, "idempotency_conflict")) };
            }
            let (agent, dispatched) = lease_owner(tx, lease, now())?;
            if !dispatched && state != "cancelled" {
                return Err(fault(409, "run_dispatch_required"));
            }
            if state == "failed" && !dispatch_stopping(tx, &lease.run_id)? {
                recover_remote(tx, &lease.run_id, &agent)?;
            } else {
                let (state, report) = if state == "failed" {
                    ("cancelled", json!({"error":{"code":"cancelled"}}))
                } else {
                    (state, report)
                };
                finish_run(tx, &lease.run_id, &agent, state, report)?;
            }
            release(tx, &lease.run_id)?;
            tx.execute(
                "INSERT INTO commands(scope,key,fingerprint,response,run_id) VALUES('remote.settle',?,?,'{}',?)",
                params![key, fingerprint, lease.run_id],
            )?;
            crate::lifecycle::reconcile(tx)
        })
    }

    pub fn recover_expired_run_leases(&self) -> PResult<()> {
        self.board_transaction(|tx| recover_leases(tx, now(), false))
    }
}

impl RunLease {
    pub fn belongs_to(&self, worker_id: &str) -> bool {
        self.worker_id == worker_id
    }
}

fn dispatch(tx: &Transaction<'_>, lease: &RunLease) -> PResult<()> {
    let (_, dispatched) = lease_owner(tx, lease, now())?;
    if dispatched {
        return Err(fault(409, "run_already_dispatched"));
    }
    if dispatch_stopping(tx, &lease.run_id)? {
        return Err(fault(409, "run_dispatch_cancelled"));
    }
    tx.execute(
        "UPDATE run_leases SET dispatched=1 WHERE run_id=?",
        [&lease.run_id],
    )?;
    Ok(())
}

fn dispatch_stopping(tx: &Transaction<'_>, run: &str) -> PResult<bool> {
    Ok(tx.query_row(
        "SELECT cancel_requested OR EXISTS(SELECT 1 FROM run_pauses WHERE run_id=runs.id)
         FROM runs WHERE id=?",
        [run],
        |row| row.get(0),
    )?)
}

// Never replay a command whose side effects may have escaped the scratch directory.
fn recover_remote(tx:&Transaction<'_>,run:&str,agent:&str)->PResult<()> {
    if tx.query_row("SELECT EXISTS(SELECT 1 FROM commands WHERE run_id=? AND scope='remote.shell')",[run],|r|r.get::<_,bool>(0))? {
        finish_run(tx,run,agent,"interrupted",json!({"error":{"code":"interrupted_outcome_unknown"}}))
    } else {
        requeue(tx,run)
    }
}

fn requeue(tx: &Transaction<'_>, run: &str) -> PResult<()> {
    tx.execute("UPDATE runs SET state='queued' WHERE id=?", [run])?;
    Ok(())
}

fn deadline(at: i64, duration: Duration) -> PResult<i64> {
    let milliseconds = i64::try_from(duration.as_millis())
        .ok()
        .filter(|value| (1..=300_000).contains(value))
        .ok_or_else(|| fault(400, "invalid_run_lease_duration"))?;
    Ok(at + milliseconds)
}

fn lease_owner(tx: &Transaction<'_>, lease: &RunLease, at: i64) -> PResult<(String, bool)> {
    tx.query_row(
        "SELECT r.instance_id,l.dispatched FROM run_leases l JOIN runs r ON r.id=l.run_id
         WHERE r.id=? AND r.state='running' AND l.worker_id=? AND l.generation=? AND l.token=?
           AND l.expires_at>?",
        params![
            lease.run_id,
            lease.worker_id,
            lease.generation,
            lease.token,
            at
        ],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )
    .optional()?
    .ok_or_else(|| fault(409, "run_lease_lost"))
}

pub(crate) fn require_dispatched_lease(tx: &Transaction<'_>, lease: &RunLease) -> PResult<()> {
    let (_, dispatched) = lease_owner(tx, lease, now())?;
    if !dispatched {
        return Err(fault(409, "run_dispatch_required"));
    }
    Ok(())
}

fn release(tx: &Transaction<'_>, run_id: &str) -> PResult<()> {
    tx.execute(
        "UPDATE run_leases SET expires_at=NULL WHERE run_id=?",
        [run_id],
    )?;
    Ok(())
}

/// On coordinator restart, release claims with no dispatch and recover
/// remote text Runs. The existing session recovery resolves local dispatches.
pub(super) fn recover_unstarted_leases(tx: &Transaction<'_>) -> PResult<()> {
    recover_leases(tx, i64::MAX, true)
}

fn recover_leases(tx: &Transaction<'_>, at: i64, unstarted_only: bool) -> PResult<()> {
    let rows = {
        let mut statement = tx.prepare(
            "SELECT r.id,r.instance_id,r.cancel_requested,l.dispatched,d.run_id IS NOT NULL,
                     EXISTS(SELECT 1 FROM run_pauses p WHERE p.run_id=r.id)
             FROM run_leases l JOIN runs r ON r.id=l.run_id
             LEFT JOIN remote_run_dispatches d ON d.run_id=l.run_id AND d.generation=l.generation
             WHERE l.expires_at<=? AND r.state='running'
               AND (NOT ? OR l.dispatched=0 OR d.run_id IS NOT NULL)
             ORDER BY l.expires_at,l.run_id",
        )?;
        statement
            .query_map(params![at, unstarted_only], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, bool>(2)?,
                    row.get::<_, bool>(3)?,
                    row.get::<_, bool>(4)?,
                    row.get::<_, bool>(5)?,
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?
    };
    for (run, agent, cancelled, dispatched, remote, paused) in rows {
        if dispatched && !remote {
            finish_run(
                tx,
                &run,
                &agent,
                "interrupted",
                json!({"error":{"code":"interrupted_outcome_unknown"}}),
            )?;
        } else if cancelled || (remote && paused) {
            finish_run(
                tx,
                &run,
                &agent,
                "cancelled",
                json!({"error":{"code":"cancelled"}}),
            )?;
        } else if remote {
            recover_remote(tx,&run,&agent)?;
        } else {
            requeue(tx, &run)?;
        }
        release(tx, &run)?;
        event(
            tx,
            "run.lease_released",
            &run,
            json!({"dispatched":dispatched,"remote":remote}),
        )?;
    }
    Ok(())
}

impl Store {
    // Reserve the side effect before the executor runs it. A lost response
    // cannot grant a second permission for the same invocation.
    pub fn remote_tool_permit(&self,lease:&RunLease,tool:&str,id:&str,digest:&str)->PResult<()> {
        self.for_execution(lease.clone()).board_transaction(|tx|{
            let run=&lease.run_id;
            let denied=||fault(403,"remote_tool_denied");
            if dispatch_stopping(tx,run)? || id.is_empty() || id.len()>256 || digest.len()!=71 {return Err(denied());}
            let (task,raw):(String,String)=tx.query_row(
                "SELECT m.task_id,i.snapshot FROM board_members m JOIN runs r ON r.id=m.run_id
                 JOIN instances i ON i.id=r.instance_id JOIN board_portable_tasks p ON p.task_id=m.task_id
                 WHERE m.run_id=? AND m.claimed_task_id=m.task_id",[run],|r|Ok((r.get(0)?,r.get(1)?))).optional()?.ok_or_else(denied)?;
            let required=crate::board::task_tools(tx,&task)?;
            let snapshot:Value=serde_json::from_str(&raw)?;
            let preset=crate::presets::runtime_preset(&snapshot)?;
            let kind=AntKind::from_preset(&preset.name,&preset.version);
            let settings=crate::settings::Settings::load(tx)?;
            if required.is_empty() || !crate::board::portable_tools(&required)
                || (tool!="publish_file" && !required.iter().any(|t|t==tool))
                || !crate::board::capable(tx,&settings,kind,&snapshot,&required)?
                || settings.effective_permissions(tx,kind.unwrap_or(AntKind::Worker))?.mode!=Some(permissions::ApprovalMode::FullAccess)
            {return Err(denied());}
            let key=crate::workspaces::digest(serde_json::to_vec(&(run,id))?);
            if tool=="bash" && tx.execute("INSERT INTO commands(scope,key,fingerprint,response,run_id) VALUES('remote.shell',?,?,'{}',?) ON CONFLICT(scope,key) DO NOTHING",
                    params![key,digest,run])?==0 {return Err(fault(409,"shell_already_reserved"));}
            event(tx,"execution.tool_started",run,json!({"worker_id":lease.worker_id,"generation":lease.generation,"data":{"call":{"id":key,"name":tool,"digest":digest}}}))
        })
    }
}
