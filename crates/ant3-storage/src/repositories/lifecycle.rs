//! SQL operations for instance lifecycle transitions.

use crate::PResult;
use rusqlite::{OptionalExtension as _, Transaction, params};

pub fn instance_state_tx(tx: &Transaction<'_>, agent: &str) -> PResult<Option<String>> {
    Ok(tx
        .query_row("SELECT state FROM instances WHERE id=?", [agent], |row| {
            row.get(0)
        })
        .optional()?)
}

pub fn active_instance_runs_tx(
    tx: &Transaction<'_>,
    agent: &str,
) -> PResult<Vec<(String, String)>> {
    let mut statement = tx.prepare(
        "SELECT id,state FROM runs WHERE instance_id=?
         AND state IN ('queued','running','waiting') AND cancel_requested=0",
    )?;
    Ok(statement
        .query_map([agent], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<Result<Vec<_>, _>>()?)
}

pub fn instance_has_active_runs_tx(tx: &Transaction<'_>, agent: &str) -> PResult<bool> {
    Ok(tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM runs WHERE instance_id=?
         AND state IN ('queued','running','waiting'))",
        [agent],
        |row| row.get(0),
    )?)
}

pub fn set_instance_state_tx(tx: &Transaction<'_>, agent: &str, state: &str) -> PResult<()> {
    tx.execute(
        "UPDATE instances SET state=? WHERE id=?",
        params![state, agent],
    )?;
    Ok(())
}

pub fn expiring_instances_tx(tx: &Transaction<'_>, at: i64) -> PResult<Vec<String>> {
    let mut statement =
        tx.prepare("SELECT id FROM instances i WHERE state!='terminated' AND expires_at<=?
         AND NOT EXISTS(SELECT 1 FROM runs r JOIN events e ON e.ledger_run_id=r.id
             WHERE r.instance_id=i.id AND r.state IN ('queued','running','waiting')
               AND e.kind='task.input_received' AND e.ledger_root_id IS NOT NULL
               AND json_extract(e.body,'$.restore_terminated')=1)")?;
    Ok(statement
        .query_map([at], |row| row.get(0))?
        .collect::<Result<Vec<_>, _>>()?)
}

pub fn draining_instances_tx(tx: &Transaction<'_>) -> PResult<Vec<String>> {
    let mut statement = tx.prepare(
        "SELECT id FROM instances WHERE state='draining'
         AND NOT EXISTS(SELECT 1 FROM runs WHERE instance_id=instances.id
             AND state IN ('queued','running','waiting'))",
    )?;
    Ok(statement
        .query_map([], |row| row.get(0))?
        .collect::<Result<Vec<_>, _>>()?)
}

pub fn exists_tx(tx: &Transaction<'_>, agent: &str) -> PResult<bool> {
    Ok(tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM instances WHERE id=?)",
        [agent],
        |row| row.get(0),
    )?)
}

pub fn active_sessions_tx(tx: &Transaction<'_>) -> PResult<Vec<String>> {
    let mut statement =
        tx.prepare("SELECT id FROM instances WHERE state IN ('busy','draining')")?;
    Ok(statement
        .query_map([], |row| row.get(0))?
        .collect::<Result<Vec<_>, _>>()?)
}

pub fn drain_tx(
    tx: &Transaction<'_>,
    agent: &str,
    expired: bool,
    at: i64,
) -> PResult<serde_json::Value> {
    drain_instance_tx(tx, agent, expired, at, energy_unknown_cost_tx(tx)?)
}

pub fn reconcile_tx(tx: &Transaction<'_>, at: i64) -> PResult<()> {
    let unknown_cost = energy_unknown_cost_tx(tx)?;
    for agent in expiring_instances_tx(tx, at)? {
        drain_instance_tx(tx, &agent, true, at, unknown_cost)?;
    }
    for agent in draining_instances_tx(tx)? {
        drain_instance_tx(tx, &agent, false, at, unknown_cost)?;
    }
    Ok(())
}

impl crate::Database {
    pub fn reconcile_lifecycle(&self, at: i64, unknown_cost: i64) -> PResult<()> {
        self.immediate_transaction(|tx| {
            for agent in expiring_instances_tx(tx, at)? {
                drain_expired_tx(tx, &agent, at, unknown_cost)?;
            }
            for agent in draining_instances_tx(tx)? {
                drain_instance_tx(tx, &agent, false, at, unknown_cost)?;
            }
            Ok(())
        })
    }

    pub fn drain_instance(&self, agent: &str, reason: &str, at: i64) -> PResult<serde_json::Value> {
        self.immediate_transaction(|tx| {
            let previous = instance_state_tx(tx, agent)?
                .ok_or_else(|| crate::fault(404, "instance_not_found"))?;
            if previous == "terminated" {
                return Ok(serde_json::json!({"id":agent,"state":previous}));
            }
            let next = if instance_has_active_runs_tx(tx, agent)? {
                "draining"
            } else {
                "terminated"
            };
            set_instance_state_tx(tx, agent, next)?;
            if previous != next {
                crate::repositories::events::append_tx(
                    tx,
                    "instance.transitioned",
                    agent,
                    &serde_json::json!({"from":previous,"to":next,"reason":reason}),
                    at,
                )?;
            }
            Ok(serde_json::json!({"id":agent,"state":next}))
        })
    }

    pub fn instance_state(&self, agent: &str) -> PResult<Option<String>> {
        let connection = self.lock()?;
        Ok(connection
            .query_row("SELECT state FROM instances WHERE id=?", [agent], |row| {
                row.get(0)
            })
            .optional()?)
    }

    pub fn transition_instance(
        &self,
        agent: &str,
        state: &str,
        reason: Option<&str>,
        at: i64,
    ) -> PResult<serde_json::Value> {
        self.immediate_transaction(|tx| {
            let previous = instance_state_tx(tx, agent)?
                .ok_or_else(|| crate::fault(404, "instance_not_found"))?;
            set_instance_state_tx(tx, agent, state)?;
            let mut body = serde_json::json!({"from":previous,"to":state});
            if let Some(reason) = reason {
                body["reason"] = serde_json::Value::String(reason.to_owned());
            }
            crate::repositories::events::append_tx(tx, "instance.transitioned", agent, &body, at)?;
            Ok(serde_json::json!({"id":agent,"state":state}))
        })
    }

    pub fn instance_exists(&self, agent: &str) -> PResult<bool> {
        let connection = self.lock()?;
        Ok(connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM instances WHERE id=?)",
            [agent],
            |row| row.get(0),
        )?)
    }

    pub fn active_sessions(&self) -> PResult<Vec<String>> {
        let connection = self.lock()?;
        let mut statement =
            connection.prepare("SELECT id FROM instances WHERE state IN ('busy','draining')")?;
        statement
            .query_map([], |row| row.get(0))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(Into::into)
    }
}

fn drain_expired_tx(tx: &Transaction<'_>, agent: &str, at: i64, unknown_cost: i64) -> PResult<()> {
    drain_instance_tx(tx, agent, true, at, unknown_cost).map(|_| ())
}

pub fn energy_unknown_cost_tx(tx: &Transaction<'_>) -> PResult<i64> {
    Ok(tx
        .query_row(
            "SELECT json_extract(value,'$.unknown_cost') FROM settings WHERE key='energy'",
            [],
            |row| row.get::<_, Option<i64>>(0),
        )
        .optional()?
        .flatten()
        .unwrap_or(1_500))
}

fn drain_instance_tx(
    tx: &Transaction<'_>,
    agent: &str,
    expired: bool,
    at: i64,
    unknown_cost: i64,
) -> PResult<serde_json::Value> {
    let previous =
        instance_state_tx(tx, agent)?.ok_or_else(|| crate::fault(404, "instance_not_found"))?;
    if previous == "terminated" {
        return Ok(serde_json::json!({"id":agent,"state":previous}));
    }
    if expired {
        for (run, state) in active_instance_runs_tx(tx, agent)? {
            crate::repositories::events::append_tx(
                tx,
                "run.cancel_requested",
                &run,
                &serde_json::json!({"reason":"ttl_expired","instance_id":agent}),
                at,
            )?;
            if state == "running" {
                crate::repositories::runs::set_run_cancelled_tx(tx, &run)?;
            } else {
                cancel_parked_run_tx(tx, &run, agent, at, unknown_cost)?;
            }
        }
    }
    let active = instance_has_active_runs_tx(tx, agent)?;
    let next = if active { "draining" } else { "terminated" };
    set_instance_state_tx(tx, agent, next)?;
    if previous != next {
        crate::repositories::events::append_tx(
            tx,
            "instance.transitioned",
            agent,
            &serde_json::json!({
                "from":previous,
                "to":next,
                "reason":if expired {"ttl_expired"} else {"drain"}
            }),
            at,
        )?;
    }
    Ok(serde_json::json!({"id":agent,"state":next}))
}

pub fn cancel_parked_run_tx(
    tx: &Transaction<'_>,
    run: &str,
    agent: &str,
    at: i64,
    unknown_cost: i64,
) -> PResult<()> {
    let previous = crate::repositories::runs::report_tx(tx, run)?;
    let mut report: serde_json::Value = previous
        .as_deref()
        .map(serde_json::from_str)
        .transpose()?
        .unwrap_or_else(|| serde_json::json!({}));
    if let Some(fields) = report.as_object_mut() {
        fields.remove("wait");
        fields.remove("question");
    }
    report["error"] = serde_json::json!({"code":"cancelled"});
    crate::repositories::runs::set_run_cancelled_tx(tx, run)?;
    crate::repositories::runs::settle_cleanup_tx(tx, run, agent, "cancelled", &report, at)?;
    #[cfg_attr(not(debug_assertions), allow(unused_mut))]
    let mut settled = serde_json::json!({"instance_id":agent,"state":"cancelled"});
    #[cfg(debug_assertions)]
    {
        settled["debug_build"] = serde_json::json!(true);
    }
    crate::repositories::events::append_tx(tx, "run.settled", run, &settled, at)?;
    settle_energy_tx(tx, run, &report, at, unknown_cost)
}

pub fn settle_energy_tx(
    tx: &Transaction<'_>,
    run: &str,
    report: &serde_json::Value,
    at: i64,
    unknown_cost: i64,
) -> PResult<()> {
    let Some(root) = crate::repositories::energy::root_for_run(tx, run)? else {
        return Ok(());
    };
    if crate::repositories::energy::settled(tx, run)? {
        return Ok(());
    }
    let reserved = crate::repositories::energy::reserve_sum(tx, run)?;
    crate::repositories::energy::update_reserved(tx, &root, reserved)?;
    let billed = crate::repositories::energy::usage_sum(tx, run)?;
    let usage = report["usage"].as_object();
    let (cost, kind) = if let Some(usage) = usage {
        (
            usage["input"]
                .as_u64()
                .unwrap_or_default()
                .saturating_add(usage["output"].as_u64().unwrap_or_default())
                .min(i64::MAX as u64) as i64,
            "settle",
        )
    } else {
        (unknown_cost, "settle_unknown")
    };
    crate::repositories::energy::add_spent(tx, &root, cost.saturating_sub(billed).max(0))?;
    let (budget, reserved, spent, refunded) = crate::repositories::energy::balance(tx, &root)?;
    if !crate::repositories::events::append_ledger_tx(
        tx,
        "board.energy_posted",
        &root,
        Some(run),
        &serde_json::json!({
            "run_id":run,
            "kind":kind,
            "amount":cost,
            "available":budget + refunded - spent - reserved
        }),
        at,
    )? {
        return Err(crate::fault(409, "energy_already_settled"));
    }
    Ok(())
}
