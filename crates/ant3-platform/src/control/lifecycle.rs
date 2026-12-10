//! Persisted deadlines and graceful retirement, independent of live cancellation tokens.
use crate::{
    domain::*,
    store::{Store, event},
};
use rusqlite::{OptionalExtension, Transaction, params};
use serde_json::{Value, json};

pub(crate) fn drain(tx: &Transaction<'_>, agent: &str, expired: bool) -> PResult<Value> {
    let state: String = tx
        .query_row("SELECT state FROM instances WHERE id=?", [agent], |r| {
            r.get(0)
        })
        .optional()?
        .ok_or_else(|| fault(404, "instance_not_found"))?;
    if state == "terminated" {
        return Ok(json!({"id":agent,"state":state}));
    }
    if expired {
        let mut statement = tx.prepare("SELECT id,state FROM runs WHERE instance_id=? AND state IN ('queued','running','waiting') AND cancel_requested=0")?;
        let runs = statement
            .query_map([agent], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        drop(statement);
        for (run, state) in runs {
            event(
                tx,
                "run.cancel_requested",
                &run,
                json!({"reason":"ttl_expired","instance_id":agent}),
            )?;
            if state == "running" {
                tx.execute("UPDATE runs SET cancel_requested=1 WHERE id=?", [&run])?;
            } else {
                crate::scheduling::runs::cancel_parked_run(tx, &run, agent)?;
            }
        }
    }
    let active: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM runs WHERE instance_id=? AND state IN ('queued','running','waiting'))",
        [agent],
        |r| r.get(0),
    )?;
    let next = if active { "draining" } else { "terminated" };
    tx.execute(
        "UPDATE instances SET state=? WHERE id=?",
        params![next, agent],
    )?;
    if state != next {
        event(
            tx,
            "instance.transitioned",
            agent,
            json!({"from":state,"to":next,"reason":if expired {"ttl_expired"} else {"drain"}}),
        )?;
    }
    Ok(json!({"id":agent,"state":next}))
}

pub(crate) fn reconcile(tx: &Transaction<'_>) -> PResult<()> {
    let mut statement =
        tx.prepare("SELECT id FROM instances WHERE state!='terminated' AND expires_at<=?")?;
    let agents = statement
        .query_map([now()], |r| r.get::<_, String>(0))?
        .collect::<Result<Vec<_>, _>>()?;
    drop(statement);
    for agent in agents {
        drain(tx, &agent, true)?;
    }
    let mut statement = tx.prepare("SELECT id FROM instances WHERE state='draining' AND NOT EXISTS(SELECT 1 FROM runs WHERE instance_id=instances.id AND state IN ('queued','running','waiting'))")?;
    let drained = statement
        .query_map([], |r| r.get::<_, String>(0))?
        .collect::<Result<Vec<_>, _>>()?;
    drop(statement);
    for agent in drained {
        drain(tx, &agent, false)?;
    }
    Ok(())
}

impl Store {
    pub fn reconcile_lifecycle(&self) -> PResult<()> {
        self.transaction(reconcile)
    }
}

impl Store {
    pub fn transition(&self, agent: &str, action: &str) -> PResult<Value> {
        self.transaction(|tx| {
            crate::lifecycle::reconcile(tx)?;
            if action == "drain" {
                return crate::lifecycle::drain(tx, agent, false);
            }
            let state: String = tx
                .query_row("SELECT state FROM instances WHERE id=?", [agent], |r| {
                    r.get(0)
                })
                .optional()?
                .ok_or_else(|| fault(404, "instance_not_found"))?;
            let next = match (state.as_str(), action) {
                ("ready" | "suspended", "terminate") => "terminated",
                ("ready", "suspend") => "suspended",
                ("suspended", "resume") => "ready",
                ("terminated", "terminate") => "terminated",
                ("suspended", "suspend") => "suspended",
                ("ready", "resume") => "ready",
                _ => return Err(fault(409, "invalid_transition_or_instance_busy")),
            };
            tx.execute(
                "UPDATE instances SET state=? WHERE id=?",
                params![next, agent],
            )?;
            event(
                tx,
                "instance.transitioned",
                agent,
                json!({"from":state,"to":next}),
            )?;
            Ok(json!({"id":agent,"state":next}))
        })
    }
    pub fn instance_exists(&self, agent: &str) -> PResult<bool> {
        Ok(self.lock()?.query_row(
            "SELECT EXISTS(SELECT 1 FROM instances WHERE id=?)",
            [agent],
            |r| r.get(0),
        )?)
    }
    pub fn active_sessions(&self) -> PResult<Vec<String>> {
        let connection = self.lock()?;
        let mut stmt =
            connection.prepare("SELECT id FROM instances WHERE state IN ('busy','draining')")?;
        Ok(stmt
            .query_map([], |r| r.get::<_, String>(0))?
            .collect::<std::result::Result<Vec<_>, _>>()?)
    }
}
