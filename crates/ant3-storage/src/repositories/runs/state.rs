use super::*;

pub fn run_state_instance_tx(tx: &Transaction<'_>, run: &str) -> PResult<Option<(String, String)>> {
    Ok(tx
        .query_row(
            "SELECT state,instance_id FROM runs WHERE id=?",
            [run],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?)
}

pub fn cancel_requested_tx(tx: &Transaction<'_>, run: &str) -> PResult<bool> {
    Ok(tx.query_row(
        "SELECT cancel_requested FROM runs WHERE id=?",
        [run],
        |row| row.get(0),
    )?)
}

pub fn run_json_tx(tx: &Transaction<'_>, run: &str) -> PResult<Option<String>> {
    Ok(tx
        .query_row(
            "SELECT json_object('id',id,'instance_id',instance_id,'state',state,'input',input,
                'report',json(report),'created_at',created_at,'started_at',started_at,
                'finished_at',finished_at) FROM runs WHERE id=?",
            [run],
            |row| row.get(0),
        )
        .optional()?)
}

impl crate::Database {
    pub fn cancel_run(&self, run: &str, at: i64, unknown_cost: i64) -> PResult<serde_json::Value> {
        self.cancel_run_in_scope(run, at, unknown_cost, false)
    }

    pub fn cancel_workshop_run(
        &self,
        run: &str,
        at: i64,
        unknown_cost: i64,
    ) -> PResult<serde_json::Value> {
        self.cancel_run_in_scope(run, at, unknown_cost, true)
    }

    fn cancel_run_in_scope(
        &self,
        run: &str,
        at: i64,
        unknown_cost: i64,
        workshop_only: bool,
    ) -> PResult<serde_json::Value> {
        self.immediate_transaction(|tx| {
            if workshop_only && !tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM workshop_turns WHERE run_id=?)",
                [run],
                |row| row.get::<_, bool>(0),
            )? {
                return Err(crate::fault(404, "workshop_turn_not_found"));
            }
            let (state, agent) = run_state_instance_tx(tx, run)?
                .ok_or_else(|| crate::fault(404, "run_not_found"))?;
            let parked = matches!(state.as_str(), "queued" | "waiting");
            if parked {
                crate::repositories::lifecycle::cancel_parked_run_tx(
                    tx,
                    run,
                    &agent,
                    at,
                    unknown_cost,
                )?;
            } else if state == "running" {
                set_run_cancelled_tx(tx, run)?;
            }
            crate::repositories::events::append_tx(
                tx,
                "run.cancel_requested",
                run,
                &serde_json::json!({"previous_state":state}),
                at,
            )?;
            crate::repositories::lifecycle::reconcile_tx(tx, at)?;
            Ok(serde_json::json!({
                "id":run,
                "state":if parked {"cancelled"} else {&state},
                "cancel_requested":parked || state == "running"
            }))
        })
    }

    pub fn cancel_requested(&self, run: &str) -> PResult<bool> {
        let connection = self.lock()?;
        Ok(connection.query_row(
            "SELECT cancel_requested FROM runs WHERE id=?",
            [run],
            |row| row.get(0),
        )?)
    }

    pub fn run_json(&self, run: &str) -> PResult<Option<String>> {
        let connection = self.lock()?;
        Ok(connection
            .query_row(
                "SELECT json_object('id',id,'instance_id',instance_id,'state',state,'input',input,
                    'report',json(report),'created_at',created_at,'started_at',started_at,
                    'finished_at',finished_at) FROM runs WHERE id=?",
                [run],
                |row| row.get(0),
            )
            .optional()?)
    }
}

pub fn remote_dispatch_generation_tx(tx: &Transaction<'_>, run: &str) -> PResult<Option<i64>> {
    Ok(tx
        .query_row(
            "SELECT generation FROM remote_run_dispatches WHERE run_id=?",
            [run],
            |row| row.get(0),
        )
        .optional()?)
}

pub fn clear_run_waits_tx(tx: &Transaction<'_>, run: &str) -> PResult<()> {
    tx.execute("DELETE FROM run_waits WHERE run_id=?", [run])?;
    tx.execute("DELETE FROM run_pauses WHERE run_id=?", [run])?;
    Ok(())
}

pub fn set_run_cancelled_tx(tx: &Transaction<'_>, run: &str) -> PResult<()> {
    tx.execute("UPDATE runs SET cancel_requested=1 WHERE id=?", [run])?;
    Ok(())
}

pub fn set_run_finished_tx(
    tx: &Transaction<'_>,
    run: &str,
    state: &str,
    report: &Value,
    at: i64,
) -> PResult<()> {
    tx.execute(
        "UPDATE runs SET state=?,report=?,finished_at=? WHERE id=?",
        params![state, report.to_string(), at, run],
    )?;
    Ok(())
}

pub fn expire_questions_tx(tx: &Transaction<'_>, expires_at: i64) -> PResult<()> {
    tx.execute(
        "UPDATE runs SET report=json_set(report,'$.question.expires_at',?1)
         WHERE state='waiting' AND json_extract(report,'$.question.id') IS NOT NULL
           AND json_extract(report,'$.question.expires_at') IS NULL",
        [expires_at],
    )?;
    Ok(())
}

pub fn running_runs_tx(tx: &Transaction<'_>) -> PResult<Vec<(String, String, u32)>> {
    let mut statement = tx.prepare(
        "SELECT r.id,r.instance_id,coalesce(w.resume_count,0)
         FROM runs r LEFT JOIN run_waits w ON w.run_id=r.id WHERE r.state='running'",
    )?;
    Ok(statement
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?
        .collect::<Result<Vec<_>, _>>()?)
}

pub fn cancel_allowed_tx(tx: &Transaction<'_>, run: &str) -> PResult<bool> {
    Ok(tx.query_row(
        "SELECT cancel_requested=0 FROM runs WHERE id=?",
        [run],
        |row| row.get(0),
    )?)
}

pub fn bump_resume_tx(tx: &Transaction<'_>, run: &str) -> PResult<()> {
    tx.execute(
        "INSERT INTO run_waits(run_id,resume_count,wake_at) VALUES(?1,1,NULL)
         ON CONFLICT(run_id) DO UPDATE SET resume_count=run_waits.resume_count+1,wake_at=NULL",
        [run],
    )?;
    Ok(())
}

pub fn queue_run_tx(tx: &Transaction<'_>, run: &str) -> PResult<()> {
    tx.execute("UPDATE runs SET state='queued' WHERE id=?", [run])?;
    Ok(())
}

pub fn reopen_input_cursor_tx(tx: &Transaction<'_>, run: &str) -> PResult<()> {
    tx.execute(
        "UPDATE run_input_cursors SET closed=0 WHERE run_id=?",
        [run],
    )?;
    Ok(())
}

pub fn run_state_tx(tx: &Transaction<'_>, run: &str) -> PResult<String> {
    Ok(tx.query_row("SELECT state FROM runs WHERE id=?", [run], |row| row.get(0))?)
}

pub fn question_answered_tx(tx: &Transaction<'_>, id: &str) -> PResult<bool> {
    Ok(tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM task_inputs WHERE question_id=?)",
        [id],
        |row| row.get(0),
    )?)
}

pub fn set_running_tx(tx: &Transaction<'_>, run: &str, at: i64) -> PResult<()> {
    tx.execute(
        "UPDATE runs SET state='running',started_at=coalesce(started_at,?) WHERE id=?",
        params![at, run],
    )?;
    Ok(())
}

pub fn mark_running_tx(tx: &Transaction<'_>, run: &str) -> PResult<()> {
    tx.execute("UPDATE runs SET state='running' WHERE id=?", [run])?;
    Ok(())
}

pub fn resume_wait_tx(tx: &Transaction<'_>, run: &str, resume_count: u32) -> PResult<()> {
    tx.execute(
        "UPDATE run_waits SET resume_count=?,wake_at=NULL WHERE run_id=?",
        params![resume_count, run],
    )?;
    tx.execute("DELETE FROM run_pauses WHERE run_id=?", [run])?;
    Ok(())
}

pub fn self_selected_task_tx(tx: &Transaction<'_>, run: &str) -> PResult<Option<String>> {
    Ok(tx
        .query_row(
            "SELECT t.id FROM board_tasks t JOIN board_members m ON m.task_id=t.id
             WHERE m.run_id=? AND t.run_id=m.run_id AND t.route_state='self-selected'",
            [run],
            |row| row.get(0),
        )
        .optional()?)
}

pub fn run_finish_context_tx(
    tx: &Transaction<'_>,
    run: &str,
    agent: &str,
) -> PResult<Option<(bool, bool, Option<String>)>> {
    Ok(tx
        .query_row(
            "SELECT r.cancel_requested,coalesce(w.resume_count,0)>0,r.report
             FROM runs r LEFT JOIN run_waits w ON w.run_id=r.id
             WHERE r.id=? AND r.instance_id=? AND r.state='running'",
            params![run, agent],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()?)
}

pub fn pause_reason_tx(tx: &Transaction<'_>, run: &str) -> PResult<Option<String>> {
    Ok(tx
        .query_row(
            "SELECT reason FROM run_pauses WHERE run_id=?",
            [run],
            |row| row.get(0),
        )
        .optional()?)
}

pub fn paused_tx(tx: &Transaction<'_>, run: &str) -> PResult<bool> {
    Ok(pause_reason_tx(tx, run)?.is_some())
}

pub fn resume_count_tx(tx: &Transaction<'_>, run: &str) -> PResult<u32> {
    Ok(tx.query_row(
        "SELECT coalesce((SELECT resume_count FROM run_waits WHERE run_id=?),0)",
        [run],
        |row| row.get(0),
    )?)
}

pub fn ensure_wait_tx(tx: &Transaction<'_>, run: &str, wake_at: Option<i64>) -> PResult<()> {
    match wake_at {
        Some(at) => tx.execute(
            "INSERT INTO run_waits(run_id,wake_at) VALUES(?,?)
             ON CONFLICT(run_id) DO UPDATE SET wake_at=excluded.wake_at",
            params![run, at],
        )?,
        None => tx.execute(
            "INSERT INTO run_waits(run_id,wake_at) VALUES(?,NULL)
             ON CONFLICT(run_id) DO UPDATE SET wake_at=NULL",
            [run],
        )?,
    };
    Ok(())
}

pub fn close_cursor_tx(tx: &Transaction<'_>, run: &str) -> PResult<()> {
    tx.execute(
        "UPDATE run_input_cursors SET closed=0 WHERE run_id=?",
        [run],
    )?;
    Ok(())
}

pub fn set_waiting_report_tx(tx: &Transaction<'_>, run: &str, report: &Value) -> PResult<()> {
    tx.execute(
        "UPDATE runs SET state='waiting',report=? WHERE id=?",
        params![report.to_string(), run],
    )?;
    Ok(())
}

pub fn clear_expired_leases_tx(tx: &Transaction<'_>) -> PResult<()> {
    tx.execute(
        "UPDATE run_leases SET expires_at=NULL WHERE expires_at IS NOT NULL",
        [],
    )?;
    Ok(())
}

pub fn finish_context_tx(
    tx: &Transaction<'_>,
    run: &str,
    agent: &str,
) -> PResult<Option<(bool, bool, Option<String>)>> {
    run_finish_context_tx(tx, run, agent)
}

pub fn set_waiting_tx(
    tx: &Transaction<'_>,
    run: &str,
    report: &Value,
    wake_at: Option<i64>,
) -> PResult<()> {
    ensure_wait_tx(tx, run, wake_at)?;
    reopen_input_cursor_tx(tx, run)?;
    set_waiting_report_tx(tx, run, report)
}

pub fn settle_cleanup_tx(
    tx: &Transaction<'_>,
    run: &str,
    agent: &str,
    state: &str,
    report: &Value,
    at: i64,
) -> PResult<()> {
    tx.execute("DELETE FROM run_waits WHERE run_id=?", [run])?;
    tx.execute("DELETE FROM run_pauses WHERE run_id=?", [run])?;
    set_run_finished_tx(tx, run, state, report, at)?;
    tx.execute(
        "UPDATE instances SET state=CASE
             WHEN EXISTS(
                 SELECT 1 FROM runs r2 WHERE r2.instance_id=?1 AND r2.state IN ('queued','running','waiting')
             ) THEN 'busy'
             WHEN EXISTS(
                 SELECT 1 FROM events WHERE ledger_run_id=?2 AND ledger_root_id IS NOT NULL
                   AND kind='task.input_received' AND json_extract(body,'$.restore_terminated')=1
             ) THEN 'terminated'
             ELSE 'ready'
         END,snapshot=coalesce(
            (SELECT snapshot FROM fleets WHERE id=instances.fleet_id AND wandering=1),snapshot)
         WHERE id=?1 AND state='busy'",
        params![agent, run],
    )?;
    tx.execute("DELETE FROM board_probes WHERE offered_by=?", [run])?;
    crate::repositories::ants::release_instance_tx(tx, agent, state)?;
    Ok(())
}

pub fn settle_run_tx(
    tx: &Transaction<'_>,
    run: &str,
    agent: &str,
    state: &str,
    report: &Value,
    at: i64,
) -> PResult<()> {
    settle_cleanup_tx(tx, run, agent, state, report, at)?;
    let mut settled = serde_json::json!({"instance_id":agent,"state":state});
    if report["model_recovery_exhausted"].is_object() {
        settled["model_recovery_exhausted"] = report["model_recovery_exhausted"].clone();
        settled["error"] = report["error"].clone();
    }
    if report["usage"].is_object() {
        settled["usage"] = report["usage"].clone();
    }
    #[cfg(debug_assertions)]
    {
        settled["debug_build"] = serde_json::json!(true);
    }
    crate::repositories::events::append_tx(tx, "run.settled", run, &settled, at)?;
    crate::repositories::lifecycle::settle_energy_tx(
        tx,
        run,
        report,
        at,
        crate::repositories::lifecycle::energy_unknown_cost_tx(tx)?,
    )
}

pub fn dispatch_generation_tx(tx: &Transaction<'_>, run: &str) -> PResult<Option<i64>> {
    Ok(tx
        .query_row(
            "SELECT generation FROM remote_run_dispatches WHERE run_id=?",
            [run],
            |row| row.get(0),
        )
        .optional()?)
}
