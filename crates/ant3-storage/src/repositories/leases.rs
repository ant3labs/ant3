//! SQL operations for run lease ownership and dispatch state.

use crate::PResult;
use ant3_plugin_api::lease::{ClaimedRun, RunLease};
use rusqlite::{OptionalExtension as _, Transaction, params};
use serde_json::{Value, json};

pub type ExpiredLeaseRow = (String, String, bool, bool, bool, bool);

pub struct LeaseClaimRequest<'a> {
    pub worker_id: &'a str,
    pub at: i64,
    pub expires_at: i64,
    pub remote: bool,
    pub capacity: usize,
    pub replacement: Option<&'a str>,
    pub workspace: bool,
    pub unknown_cost: i64,
}

pub fn dispatch_stopping_tx(tx: &Transaction<'_>, run: &str) -> PResult<bool> {
    Ok(tx.query_row(
        "SELECT cancel_requested OR EXISTS(SELECT 1 FROM run_pauses WHERE run_id=runs.id)
         FROM runs WHERE id=?",
        [run],
        |row| row.get(0),
    )?)
}

pub fn lease_owner_tx(
    tx: &Transaction<'_>,
    run: &str,
    worker: &str,
    generation: i64,
    token: &str,
    at: i64,
) -> PResult<Option<(String, bool)>> {
    Ok(tx
        .query_row(
            "SELECT r.instance_id,l.dispatched FROM run_leases l JOIN runs r ON r.id=l.run_id
             WHERE r.id=? AND r.state='running' AND l.worker_id=? AND l.generation=?
               AND l.token=? AND l.expires_at>?",
            params![run, worker, generation, token, at],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?)
}

pub fn mark_dispatched_tx(tx: &Transaction<'_>, run: &str) -> PResult<()> {
    tx.execute("UPDATE run_leases SET dispatched=1 WHERE run_id=?", [run])?;
    Ok(())
}

pub fn release_tx(tx: &Transaction<'_>, run: &str) -> PResult<()> {
    tx.execute(
        "UPDATE run_leases SET expires_at=NULL WHERE run_id=?",
        [run],
    )?;
    Ok(())
}

pub fn requeue_tx(tx: &Transaction<'_>, run: &str) -> PResult<()> {
    tx.execute("UPDATE runs SET state='queued' WHERE id=?", [run])?;
    Ok(())
}

pub fn worker_busy_tx(
    tx: &Transaction<'_>,
    worker: &str,
    capacity: usize,
    at: i64,
) -> PResult<bool> {
    Ok(tx.query_row(
        "SELECT count(*)>=? FROM run_leases l JOIN runs r ON r.id=l.run_id
         WHERE l.worker_id=? AND l.expires_at>? AND r.state='running'",
        params![capacity, worker, at],
        |row| row.get(0),
    )?)
}

pub fn clear_polls_before_tx(tx: &Transaction<'_>, at: i64) -> PResult<()> {
    tx.execute(
        "DELETE FROM remote_worker_polls WHERE available_until<=?",
        [at],
    )?;
    Ok(())
}

pub fn clear_worker_polls_tx(tx: &Transaction<'_>, worker: &str, workspace: &str) -> PResult<()> {
    tx.execute(
        "DELETE FROM remote_worker_polls WHERE worker_id IN (?,?)",
        params![worker, workspace],
    )?;
    Ok(())
}

pub fn save_poll_tx(tx: &Transaction<'_>, worker: &str, until: i64) -> PResult<()> {
    tx.execute(
        "INSERT INTO remote_worker_polls(worker_id,available_until) VALUES(?,?)
         ON CONFLICT(worker_id) DO UPDATE SET available_until=excluded.available_until",
        params![worker, until],
    )?;
    Ok(())
}

pub fn clear_poll_tx(tx: &Transaction<'_>, worker: &str) -> PResult<()> {
    tx.execute(
        "DELETE FROM remote_worker_polls WHERE worker_id=?",
        [worker],
    )?;
    Ok(())
}

pub fn board_member_for_run_tx(tx: &Transaction<'_>, run: &str) -> PResult<(String, String)> {
    Ok(tx.query_row(
        "SELECT root_id,task_id FROM board_members WHERE run_id=?",
        [run],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?)
}

pub fn agent_id_for_instance_tx(tx: &Transaction<'_>, instance: &str) -> PResult<Option<String>> {
    Ok(tx
        .query_row(
            "SELECT agent_id FROM swarm_incarnations WHERE instance_id=?",
            [instance],
            |row| row.get(0),
        )
        .optional()?)
}

fn checkpoint_tx(tx: &Transaction<'_>, run: &str) -> PResult<Option<Value>> {
    let Some(generation) = crate::repositories::runs::dispatch_generation_tx(tx, run)? else {
        return Ok(None);
    };
    let mut receipts = Vec::new();
    let mut remaining = 24 * 1024;
    let mut truncated = false;
    for row in crate::repositories::runs::checkpoint_receipts_tx(tx, run)? {
        if row.len() > remaining || receipts.len() == 32 {
            truncated = true;
            break;
        }
        remaining -= row.len();
        receipts.push(serde_json::from_str::<Value>(&row)?);
    }
    receipts.reverse();
    for (id, name, digest, bytes) in
        crate::repositories::runs::published_artifacts_for_run_tx(tx, run)?
    {
        receipts.push(json!({"tool":"publish","id":id,"name":name,"digest":digest,"bytes":bytes}));
    }
    Ok(Some(
        json!({"generation":generation,"committed":receipts,"truncated":truncated}),
    ))
}

fn recover_expired_evidence_tx(tx: &Transaction<'_>, at: i64) -> PResult<()> {
    let Some((run, agent, task)) = crate::repositories::runs::expired_evidence_run_tx(tx, at)?
    else {
        return Ok(());
    };
    if let Some(view) = crate::repositories::board::task_base(tx, &task)?
        && matches!(view["state"].as_str(), Some("pending" | "running"))
    {
        crate::repositories::board_transitions::settle(
            tx,
            &task,
            "failed",
            Some("evidence_source_unavailable"),
            at,
        )?;
        crate::repositories::events::append_tx(
            tx,
            "board.task_settled",
            &task,
            &json!({"state":"failed","error":"evidence_source_unavailable"}),
            at,
        )?;
    }
    crate::repositories::runs::mark_running_tx(tx, &run)?;
    crate::repositories::runs::finish_run_tx(
        tx,
        &run,
        &agent,
        "failed",
        json!({"error":{"code":"evidence_source_unavailable"}}),
        at,
    )
}

pub fn create_or_refresh_lease_tx(
    tx: &Transaction<'_>,
    run: &str,
    worker: &str,
    token: &str,
    expires: i64,
) -> PResult<i64> {
    Ok(tx.query_row(
        "INSERT INTO run_leases(run_id,worker_id,generation,token,expires_at)
         VALUES(?,?,1,?,?) ON CONFLICT(run_id) DO UPDATE SET worker_id=excluded.worker_id,
            generation=run_leases.generation+1,token=excluded.token,
            expires_at=excluded.expires_at,dispatched=0 RETURNING generation",
        params![run, worker, token, expires],
        |row| row.get(0),
    )?)
}

pub fn portable_task_tx(tx: &Transaction<'_>, run: &str) -> PResult<Option<String>> {
    Ok(tx
        .query_row(
            "SELECT m.task_id FROM board_members m JOIN board_portable_tasks p
             ON p.task_id=m.task_id WHERE m.run_id=?",
            [run],
            |row| row.get(0),
        )
        .optional()?)
}

pub fn record_remote_dispatch_tx(tx: &Transaction<'_>, run: &str, generation: i64) -> PResult<()> {
    tx.execute(
        "INSERT INTO remote_run_dispatches(run_id,generation) VALUES(?,?)
         ON CONFLICT(run_id) DO UPDATE SET generation=excluded.generation",
        params![run, generation],
    )?;
    Ok(())
}

pub fn renew_tx(tx: &Transaction<'_>, run: &str, expires: i64) -> PResult<()> {
    tx.execute(
        "UPDATE run_leases SET expires_at=? WHERE run_id=?",
        params![expires, run],
    )?;
    Ok(())
}

pub fn remote_settle_fingerprint_tx(
    tx: &Transaction<'_>,
    key: &str,
    worker: &str,
    generation: i64,
    token: &str,
) -> PResult<Option<String>> {
    Ok(tx
        .query_row(
            "SELECT c.fingerprint FROM commands c JOIN run_leases l ON l.run_id=c.run_id
             WHERE c.scope='remote.settle' AND c.key=? AND l.worker_id=?
               AND l.generation=? AND l.token=?",
            params![key, worker, generation, token],
            |row| row.get(0),
        )
        .optional()?)
}

pub fn save_remote_settle_tx(
    tx: &Transaction<'_>,
    key: &str,
    fingerprint: &str,
    run: &str,
) -> PResult<()> {
    tx.execute(
        "INSERT INTO commands(scope,key,fingerprint,response,run_id)
         VALUES('remote.settle',?,?,'{}',?)",
        params![key, fingerprint, run],
    )?;
    Ok(())
}

impl crate::Database {
    /// Atomically select and lease the next runnable Run.
    ///
    /// The caller receives a typed execution payload. It never receives a
    /// SQLite connection or transaction, so candidate selection, state
    /// transitions, polling and lease fencing remain one Storage operation.
    pub fn claim_execution(&self, request: &LeaseClaimRequest<'_>) -> PResult<Option<ClaimedRun>> {
        if !ant3_plugin_api::identity::valid_name(request.worker_id) {
            return Err(crate::fault(400, "invalid_run_worker"));
        }
        self.recover_expired_run_leases(request.at, false, request.unknown_cost)?;
        self.immediate_transaction(|tx| {
            crate::repositories::lifecycle::reconcile_tx(tx, request.at)?;
            recover_expired_evidence_tx(tx, request.at)?;
            if request.remote {
                if worker_busy_tx(tx, request.worker_id, request.capacity, request.at)? {
                    return Ok(None);
                }
                clear_polls_before_tx(tx, request.at)?;
                let workspace_poll = format!("workspace:{}", request.worker_id);
                clear_worker_polls_tx(tx, request.worker_id, &workspace_poll)?;
            }
            let candidate = crate::repositories::runs::claim_candidate_tx(
                tx,
                request.at,
                request.remote,
                request.replacement,
                request.workspace,
            )?;
            let Some((
                run,
                agent,
                task,
                input,
                snapshot,
                mut resume_count,
                state,
                question,
                operator_resume,
                wait_reason,
                model_queued_at_ms,
            )) = candidate
            else {
                if request.remote {
                    let worker = if request.workspace {
                        format!("workspace:{}", request.worker_id)
                    } else {
                        request.worker_id.to_owned()
                    };
                    save_poll_tx(tx, &worker, request.at + 4_000)?;
                }
                return Ok(None);
            };
            if request.remote {
                clear_poll_tx(tx, request.worker_id)?;
            }
            let answered = question
                .as_deref()
                .map(|id| crate::repositories::runs::question_answered_tx(tx, id))
                .transpose()?
                .unwrap_or(false);
            let timed_out = question.is_some() && !answered;
            if state == "waiting" {
                if timed_out {
                    crate::repositories::events::append_tx(
                        tx,
                        "run.question_expired",
                        &run,
                        &json!({"id":question}),
                        request.at,
                    )?;
                }
                resume_count += 1;
                if wait_reason.as_deref() == Some("model_capacity")
                    && let Some(queued_at_ms) = model_queued_at_ms
                {
                    let parked_ms = request.at.saturating_sub(queued_at_ms).max(0);
                    tx.execute(
                        "UPDATE runs SET started_at = started_at + ? WHERE id=? AND started_at IS NOT NULL",
                        params![parked_ms, run],
                    )?;
                }
                crate::repositories::runs::resume_wait_tx(tx, &run, resume_count)?;
                crate::repositories::events::append_tx(
                    tx,
                    "run.resumed",
                    &run,
                    &json!({"instance_id":agent,"resume_count":resume_count,"reason":wait_reason}),
                    request.at,
                )?;
            }
            crate::repositories::runs::set_running_tx(tx, &run, request.at)?;
            crate::repositories::events::append_tx(
                tx,
                "run.started",
                &run,
                &json!({"instance_id":agent}),
                request.at,
            )?;
            let checkpoint = checkpoint_tx(tx, &run)?;
            let mut payload = json!({
                "id":run,
                "instance_id":agent,
                "input":input,
                "checkpoint":checkpoint,
                "snapshot":serde_json::from_str::<Value>(&snapshot)?,
                "resume_count":resume_count,
                "user_answered":answered,
                "question_timed_out":timed_out,
                "operator_resume":operator_resume,
                "wait_reason":wait_reason,
                "model_queued_at_ms":model_queued_at_ms,
            });
            if let Some(task_id) = task.as_deref() {
                payload["task_id"] = json!(task_id);
            } else {
                payload["direct"] = json!(true);
                let workshop_turn: bool = tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM workshop_turns WHERE run_id=?)",
                    [&run],
                    |row| row.get(0),
                )?;
                payload["workshop_turn"] = json!(workshop_turn);
            }
            let token = uuid::Uuid::new_v4().simple().to_string();
            let generation = create_or_refresh_lease_tx(
                tx,
                &run,
                request.worker_id,
                &token,
                request.expires_at,
            )?;
            let agent_id = agent_id_for_instance_tx(tx, &agent)?.unwrap_or_else(|| agent.clone());
            payload["agent_id"] = json!(agent_id);
            crate::repositories::events::append_tx(
                tx,
                "run.claimed",
                &run,
                &json!({
                    "worker_id":request.worker_id,
                    "generation":generation,
                    "agent_id":agent_id,
                    "task_id":task,
                    "remote":request.remote
                }),
                request.at,
            )?;
            Ok(Some(ClaimedRun {
                lease: RunLease {
                    run_id: run,
                    worker_id: request.worker_id.to_owned(),
                    generation,
                    token,
                },
                payload,
            }))
        })
    }

    pub fn board_member_for_run(&self, run: &str) -> PResult<(String, String)> {
        self.transaction(|tx| board_member_for_run_tx(tx, run))
    }

    pub fn self_selected_task(&self, run: &str) -> PResult<Option<String>> {
        self.transaction(|tx| crate::repositories::runs::self_selected_task_tx(tx, run))
    }

    /// Finish a local execution while validating and releasing its lease in
    /// the same transaction as the run state transition.
    pub fn finish_run_lease(
        &self,
        lease: &ant3_plugin_api::lease::RunLease,
        state: &str,
        report: serde_json::Value,
        at: i64,
    ) -> PResult<bool> {
        self.immediate_transaction(|tx| {
            let (agent, dispatched) = lease_owner_tx(
                tx,
                &lease.run_id,
                &lease.worker_id,
                lease.generation,
                &lease.token,
                at,
            )?
            .ok_or_else(|| crate::fault(409, "run_lease_lost"))?;
            if !dispatched && state != "cancelled" {
                return Err(crate::fault(409, "run_dispatch_required"));
            }
            crate::repositories::runs::finish_run_tx(tx, &lease.run_id, &agent, state, report, at)?;
            release_tx(tx, &lease.run_id)?;
            crate::repositories::lifecycle::reconcile_tx(tx, at)?;
            Ok(crate::repositories::runs::run_state_tx(tx, &lease.run_id)? == "completed")
        })
    }

    /// Finish a remote execution with idempotent settlement and the recovery
    /// path for a lost remote response.
    pub fn finish_remote_dispatch(
        &self,
        lease: &ant3_plugin_api::lease::RunLease,
        state: &str,
        report: serde_json::Value,
        at: i64,
    ) -> PResult<()> {
        let fingerprint = serde_json::json!({"state":state,"report":report}).to_string();
        if state == "failed" && self.recover_remote_dispatch(lease, &fingerprint, &report, at)? {
            return Ok(());
        }
        self.immediate_transaction(|tx| {
            let key = format!("{}:{}", lease.run_id, lease.generation);
            if let Some(saved) = remote_settle_fingerprint_tx(
                tx,
                &key,
                &lease.worker_id,
                lease.generation,
                &lease.token,
            )? {
                return if saved == fingerprint {
                    Ok(())
                } else {
                    Err(crate::fault(409, "idempotency_conflict"))
                };
            }
            let (agent, dispatched) = lease_owner_tx(
                tx,
                &lease.run_id,
                &lease.worker_id,
                lease.generation,
                &lease.token,
                at,
            )?
            .ok_or_else(|| crate::fault(409, "run_lease_lost"))?;
            if !dispatched && state != "cancelled" {
                return Err(crate::fault(409, "run_dispatch_required"));
            }
            if state == "failed" && !dispatch_stopping_tx(tx, &lease.run_id)? {
                recover_remote_tx(tx, &lease.run_id, &agent, at)?;
            } else {
                let (settled_state, settled_report) = if state == "failed" {
                    (
                        "cancelled",
                        serde_json::json!({"error":{"code":"cancelled"}}),
                    )
                } else {
                    (state, report.clone())
                };
                crate::repositories::runs::finish_run_tx(
                    tx,
                    &lease.run_id,
                    &agent,
                    settled_state,
                    settled_report,
                    at,
                )?;
            }
            release_tx(tx, &lease.run_id)?;
            record_remote_usage_tx(tx, &lease.run_id, &report, at)?;
            save_remote_settle_tx(tx, &key, &fingerprint, &lease.run_id)?;
            crate::repositories::lifecycle::reconcile_tx(tx, at)
        })
    }
}

fn record_remote_usage_tx(
    tx: &Transaction<'_>,
    run: &str,
    report: &serde_json::Value,
    at: i64,
) -> PResult<()> {
    let usage = report.get("usage").filter(|value| value.is_object());
    let tokens = usage
        .map(|value| {
            value["input"]
                .as_u64()
                .unwrap_or_default()
                .saturating_add(value["output"].as_u64().unwrap_or_default())
                .min(i64::MAX as u64) as i64
        })
        .unwrap_or(0);
    let unknown = usage.is_none();
    if tokens > 0 {
        tx.execute(
            "INSERT INTO run_usage(run_id,tokens,updated_at) VALUES(?1,?3,?2)
             ON CONFLICT(run_id) DO UPDATE SET tokens=tokens+excluded.tokens,updated_at=excluded.updated_at",
            rusqlite::params![run, at, tokens],
        )?;
    }
    tx.execute(
        "INSERT INTO global_model_usage(at,purpose,tokens,unknown_usage) VALUES(?1,'execution',?2,?3)",
        rusqlite::params![at, tokens.max(0), unknown as i64],
    )?;
    // Keep rows bounded by the configured budget window (matching GlobalBudgetGuard).
    let window_seconds: i64 = tx
        .query_row(
            "SELECT COALESCE(json_extract(value,'$.window_seconds'),86400) FROM settings WHERE key='global_budget'",
            [],
            |row| row.get(0),
        )
        .unwrap_or(86_400);
    let keep_ms = window_seconds.max(1).saturating_mul(1000).max(24 * 60 * 60 * 1000);
    tx.execute(
        "DELETE FROM global_model_usage WHERE at < ?",
        rusqlite::params![at.saturating_sub(keep_ms)],
    )?;
    Ok(())
}

fn recover_remote_tx(tx: &Transaction<'_>, run: &str, agent: &str, at: i64) -> PResult<()> {
    if has_remote_shell_tx(tx, run)? {
        crate::repositories::runs::finish_run_tx(
            tx,
            run,
            agent,
            "interrupted",
            serde_json::json!({"error":{"code":"interrupted_outcome_unknown"}}),
            at,
        )
    } else {
        requeue_tx(tx, run)
    }
}

impl crate::Database {
    pub fn recover_remote_dispatch(
        &self,
        lease: &ant3_plugin_api::lease::RunLease,
        fingerprint: &str,
        report: &serde_json::Value,
        at: i64,
    ) -> PResult<bool> {
        self.immediate_transaction(|tx| {
            let key = format!("{}:{}", lease.run_id, lease.generation);
            if let Some(saved) = remote_settle_fingerprint_tx(
                tx,
                &key,
                &lease.worker_id,
                lease.generation,
                &lease.token,
            )? {
                if saved != fingerprint {
                    return Err(crate::fault(409, "idempotency_conflict"));
                }
                return Ok(true);
            }
            let owner = lease_owner_tx(
                tx,
                &lease.run_id,
                &lease.worker_id,
                lease.generation,
                &lease.token,
                at,
            )?
            .ok_or_else(|| crate::fault(409, "run_lease_lost"))?;
            if !owner.1 {
                return Err(crate::fault(409, "run_dispatch_required"));
            }
            if dispatch_stopping_tx(tx, &lease.run_id)? || has_remote_shell_tx(tx, &lease.run_id)? {
                return Ok(false);
            }
            requeue_tx(tx, &lease.run_id)?;
            release_tx(tx, &lease.run_id)?;
            record_remote_usage_tx(tx, &lease.run_id, report, at)?;
            save_remote_settle_tx(tx, &key, fingerprint, &lease.run_id)?;
            crate::repositories::events::append_tx(
                tx,
                "run.lease_released",
                &lease.run_id,
                &serde_json::json!({"dispatched":true,"remote":true,"requeued":true}),
                at,
            )?;
            crate::repositories::lifecycle::reconcile_tx(tx, at)?;
            Ok(true)
        })
    }
}

pub fn has_remote_shell_tx(tx: &Transaction<'_>, run: &str) -> PResult<bool> {
    Ok(tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM commands WHERE run_id=? AND scope='remote.shell')",
        [run],
        |row| row.get(0),
    )?)
}

impl crate::Database {
    pub fn portable_task(&self, run: &str) -> PResult<Option<String>> {
        self.transaction(|tx| portable_task_tx(tx, run))
    }

    pub fn begin_remote_dispatch(
        &self,
        lease: &ant3_plugin_api::lease::RunLease,
        task: &str,
        self_selected: bool,
        at: i64,
    ) -> PResult<()> {
        self.immediate_transaction(|tx| {
            let owner = lease_owner_tx(
                tx,
                &lease.run_id,
                &lease.worker_id,
                lease.generation,
                &lease.token,
                at,
            )?
            .ok_or_else(|| crate::fault(409, "run_lease_lost"))?;
            if owner.1 {
                return Ok(());
            }
            if dispatch_stopping_tx(tx, &lease.run_id)? {
                return Err(crate::fault(409, "run_dispatch_cancelled"));
            }
            let scope = crate::repositories::board::scope(tx, &lease.run_id)?
                .ok_or_else(|| crate::fault(403, "board_run_not_authorized"))?;
            let portable = portable_task_tx(tx, &lease.run_id)?
                .ok_or_else(|| crate::fault(403, "run_not_portable"))?;
            if portable != task {
                return Err(crate::fault(409, "board_task_claim_mismatch"));
            }
            mark_dispatched_tx(tx, &lease.run_id)?;
            crate::repositories::board_transitions::claim_with_event(
                tx,
                task,
                &scope.agent,
                &lease.run_id,
                self_selected,
                at,
            )?;
            record_remote_dispatch_tx(tx, &lease.run_id, lease.generation)
        })
    }

    pub fn begin_run_dispatch(
        &self,
        lease: &ant3_plugin_api::lease::RunLease,
        at: i64,
    ) -> PResult<()> {
        self.immediate_transaction(|tx| {
            let owner = lease_owner_tx(
                tx,
                &lease.run_id,
                &lease.worker_id,
                lease.generation,
                &lease.token,
                at,
            )?
            .ok_or_else(|| crate::fault(409, "run_lease_lost"))?;
            if owner.1 {
                return Err(crate::fault(409, "run_already_dispatched"));
            }
            if dispatch_stopping_tx(tx, &lease.run_id)? {
                return Err(crate::fault(409, "run_dispatch_cancelled"));
            }
            mark_dispatched_tx(tx, &lease.run_id)
        })
    }

    pub fn renew_run_lease(
        &self,
        lease: &ant3_plugin_api::lease::RunLease,
        expires_at: i64,
        at: i64,
    ) -> PResult<()> {
        self.immediate_transaction(|tx| {
            lease_owner_tx(
                tx,
                &lease.run_id,
                &lease.worker_id,
                lease.generation,
                &lease.token,
                at,
            )?
            .ok_or_else(|| crate::fault(409, "run_lease_lost"))?;
            renew_tx(tx, &lease.run_id, expires_at)
        })
    }
}

pub fn reserve_remote_shell_tx(
    tx: &Transaction<'_>,
    key: &str,
    digest: &str,
    run: &str,
) -> PResult<bool> {
    Ok(tx.execute(
        "INSERT INTO commands(scope,key,fingerprint,response,run_id)
         VALUES('remote.shell',?,?,'{}',?) ON CONFLICT(scope,key) DO NOTHING",
        params![key, digest, run],
    )? == 1)
}

impl crate::Database {
    pub fn reserve_remote_tool(
        &self,
        lease: &ant3_plugin_api::lease::RunLease,
        tool: &str,
        key: &str,
        digest: &str,
        at: i64,
    ) -> PResult<()> {
        self.immediate_transaction(|tx| {
            let (_, dispatched) = lease_owner_tx(
                tx,
                &lease.run_id,
                &lease.worker_id,
                lease.generation,
                &lease.token,
                at,
            )?
            .ok_or_else(|| crate::fault(409, "run_lease_lost"))?;
            if !dispatched || dispatch_stopping_tx(tx, &lease.run_id)? {
                return Err(crate::fault(403, "remote_tool_denied"));
            }
            if tool == "shell.run" && !reserve_remote_shell_tx(tx, key, digest, &lease.run_id)? {
                return Err(crate::fault(409, "shell_already_reserved"));
            }
            crate::repositories::events::append_tx(
                tx,
                "execution.tool_started",
                &lease.run_id,
                &serde_json::json!({
                    "worker_id":lease.worker_id,
                    "generation":lease.generation,
                    "data":{"call":{"id":key,"name":tool,"digest":digest}}
                }),
                at,
            )?;
            lease_owner_tx(
                tx,
                &lease.run_id,
                &lease.worker_id,
                lease.generation,
                &lease.token,
                at,
            )?
            .ok_or_else(|| crate::fault(409, "run_lease_lost"))?;
            Ok(())
        })
    }
}

pub fn expired_lease_rows_tx(
    tx: &Transaction<'_>,
    at: i64,
    unstarted_only: bool,
) -> PResult<Vec<ExpiredLeaseRow>> {
    let mut statement = tx.prepare(
        "SELECT r.id,r.instance_id,r.cancel_requested,l.dispatched,d.run_id IS NOT NULL,
                EXISTS(SELECT 1 FROM run_pauses p WHERE p.run_id=r.id)
         FROM run_leases l JOIN runs r ON r.id=l.run_id
         LEFT JOIN remote_run_dispatches d ON d.run_id=l.run_id AND d.generation=l.generation
         WHERE l.expires_at<=? AND r.state='running'
           AND (NOT ? OR l.dispatched=0 OR d.run_id IS NOT NULL)
         ORDER BY l.expires_at,l.run_id",
    )?;
    Ok(statement
        .query_map(params![at, unstarted_only], |row| {
            Ok((
                row.get(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
                row.get(5)?,
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?)
}

impl crate::Database {
    pub fn recover_expired_run_leases(
        &self,
        at: i64,
        unstarted_only: bool,
        unknown_cost: i64,
    ) -> PResult<()> {
        self.immediate_transaction(|tx| {
            recover_expired_run_leases_tx(tx, at, unstarted_only, unknown_cost)
        })
    }
}

pub fn recover_expired_run_leases_tx(
    tx: &Transaction<'_>,
    at: i64,
    unstarted_only: bool,
    unknown_cost: i64,
) -> PResult<()> {
    for (run, agent, cancelled, dispatched, remote, paused) in
        expired_lease_rows_tx(tx, at, unstarted_only)?
    {
        crate::repositories::events::append_tx(
            tx,
            "run.lease_expired",
            &run,
            &serde_json::json!({
                "dispatched":dispatched,
                "remote":remote,
                "paused":paused,
                "cancelled":cancelled
            }),
            at,
        )?;
        if dispatched && !remote {
            settle_recovered_run_tx(
                tx,
                &run,
                &agent,
                "interrupted",
                serde_json::json!({"error":{"code":"interrupted_outcome_unknown"}}),
                at,
                unknown_cost,
            )?;
        } else if cancelled || (remote && paused) {
            settle_recovered_run_tx(
                tx,
                &run,
                &agent,
                "cancelled",
                serde_json::json!({"error":{"code":"cancelled"}}),
                at,
                unknown_cost,
            )?;
        } else if remote {
            if has_remote_shell_tx(tx, &run)? {
                settle_recovered_run_tx(
                    tx,
                    &run,
                    &agent,
                    "interrupted",
                    serde_json::json!({"error":{"code":"interrupted_outcome_unknown"}}),
                    at,
                    unknown_cost,
                )?;
            } else {
                requeue_tx(tx, &run)?;
            }
        } else {
            requeue_tx(tx, &run)?;
        }
        release_tx(tx, &run)?;
        crate::repositories::events::append_tx(
            tx,
            "run.lease_released",
            &run,
            &serde_json::json!({"dispatched":dispatched,"remote":remote}),
            at,
        )?;
    }
    crate::repositories::lifecycle::reconcile_tx(tx, at)
}

pub fn recover_unstarted_leases_tx(tx: &Transaction<'_>, at: i64) -> PResult<()> {
    for (run, agent, cancelled, dispatched, remote, paused) in
        expired_lease_rows_tx(tx, i64::MAX, true)?
    {
        if dispatched && !remote {
            crate::repositories::runs::finish_run_tx(
                tx,
                &run,
                &agent,
                "interrupted",
                serde_json::json!({"error":{"code":"interrupted_outcome_unknown"}}),
                at,
            )?;
        } else if cancelled || (remote && paused) {
            crate::repositories::runs::finish_run_tx(
                tx,
                &run,
                &agent,
                "cancelled",
                serde_json::json!({"error":{"code":"cancelled"}}),
                at,
            )?;
        } else if remote {
            if has_remote_shell_tx(tx, &run)? {
                crate::repositories::runs::finish_run_tx(
                    tx,
                    &run,
                    &agent,
                    "interrupted",
                    serde_json::json!({"error":{"code":"interrupted_outcome_unknown"}}),
                    at,
                )?;
            } else {
                requeue_tx(tx, &run)?;
            }
        } else {
            requeue_tx(tx, &run)?;
        }
        release_tx(tx, &run)?;
        crate::repositories::events::append_tx(
            tx,
            "run.lease_released",
            &run,
            &serde_json::json!({"dispatched":dispatched,"remote":remote}),
            at,
        )?;
    }
    Ok(())
}

fn settle_recovered_run_tx(
    tx: &Transaction<'_>,
    run: &str,
    agent: &str,
    state: &str,
    report: serde_json::Value,
    at: i64,
    unknown_cost: i64,
) -> PResult<()> {
    crate::repositories::runs::settle_cleanup_tx(tx, run, agent, state, &report, at)?;
    crate::repositories::events::append_tx(
        tx,
        "run.settled",
        run,
        &serde_json::json!({"instance_id":agent,"state":state}),
        at,
    )?;
    crate::repositories::lifecycle::settle_energy_tx(tx, run, &report, at, unknown_cost)
}

pub fn portable_snapshot_tx(tx: &Transaction<'_>, run: &str) -> PResult<Option<(String, String)>> {
    Ok(tx
        .query_row(
            "SELECT m.task_id,i.snapshot FROM board_members m JOIN runs r ON r.id=m.run_id
         JOIN instances i ON i.id=r.instance_id JOIN board_portable_tasks p ON p.task_id=m.task_id
         WHERE m.run_id=? AND m.claimed_task_id=m.task_id",
            [run],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?)
}
