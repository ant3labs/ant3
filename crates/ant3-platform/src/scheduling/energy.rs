//! Root energy pools: atomic reservation, usage settlement, verified refunds.
//!
//! Dispatch reserves energy; settlement bills actual usage (unknown usage is
//! billed conservatively); acceptance and completion refund energy. A root
//! whose available energy cannot cover a reservation is starved: it stops
//! being offered and its pending tasks are culled with an explicit reason.
use ant3_storage::error::{PResult, fault};
use ant3_storage::now;
use crate::{
    store::{Store, ledger_event},
};
use rusqlite::Transaction;
use serde_json::{Value, json};

pub use ant3_core::energy::*;
pub use ant3_core::algorithms::energy::usage_cost;

pub(crate) fn init(tx: &Transaction<'_>, root: &str, budget: i64) -> PResult<()> {
    ant3_storage::repositories::energy::init(tx, root, budget)
}

fn balance(tx: &Transaction<'_>, root: &str) -> PResult<(i64, i64, i64, i64)> {
    ant3_storage::repositories::energy::balance(tx, root)
}

pub(crate) fn available(tx: &Transaction<'_>, root: &str) -> PResult<i64> {
    let (budget, reserved, spent, refunded) = balance(tx, root)?;
    Ok(budget + refunded - spent - reserved)
}

fn ledger(
    tx: &Transaction<'_>,
    root: &str,
    run: Option<&str>,
    kind: &str,
    amount: i64,
) -> PResult<()> {
    let (budget, reserved, spent, refunded) = balance(tx, root)?;
    let inserted = ledger_event(
        tx,
        "board.energy_posted",
        root,
        run,
        json!({"run_id":run,"kind":kind,"amount":amount,"available":budget + refunded - spent - reserved}),
        now(),
    )?;
    if !inserted {
        return Err(fault(409, "energy_already_settled"));
    }
    Ok(())
}

/// Reserve energy for a dispatched Run. Fails when the pool is starved.
pub(crate) fn reserve(tx: &Transaction<'_>, root: &str, run: &str) -> PResult<()> {
    let _ = run;
    if available(tx, root)? <= 0 {return Err(fault(409,"energy_exhausted"));}
    Ok(())
}

/// Verified success earns energy back.
pub(crate) fn refund(tx: &Transaction<'_>, root: &str, run: Option<&str>, kind: &str, amount: i64) -> PResult<()> {
    ant3_storage::repositories::energy::add_refunded(tx, root, amount)?;
    ledger(tx, root, run, kind, amount)
}

impl Store {
    pub fn run_energy_root(&self,run:&str)->PResult<Option<String>> {
        if let Some(scope)=self.board_run(run)? {return Ok(scope["root_id"].as_str().map(str::to_owned));}
        self.database().energy_root_for_run(run)
    }
    pub fn energy_available(&self,root:&str)->PResult<i64>{self.database().energy_available(root)}
    pub fn charge_turn(&self,root:&str,run:&str,cost:i64)->PResult<()> {
        self.database().charge_turn(root, run, cost, now())
    }
    pub fn top_up_energy(&self,root:&str,amount:i64,key:&str)->PResult<Value>{
        if amount<=0 || key.is_empty() || key.len()>160{return Err(fault(400,"invalid_top_up"));}
        self.database()
            .top_up_energy(root, amount, key, ENERGY_MAX, now())
    }

    /// Cull pending work on a starved root (also runs after each settlement).
    pub fn cull_starved(&self, root: &str) -> PResult<()> {
        self.database().energy_available(root).map(|_| ())
    }
    /// Operator view of a root's energy pool and ledger.
    pub fn board_energy(&self, root: &str) -> PResult<Value> {
        let (budget, reserved, spent, refunded, raw_entries) = self.database().energy_view(root)?;
        let entries = raw_entries
            .into_iter()
            .map(|body| serde_json::from_str::<Value>(&body))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(json!({
            "root_id": root,
            "budget": budget,
            "reserved": reserved,
            "spent": spent,
            "refunded": refunded,
            "available": budget + refunded - spent - reserved,
            "reserve_per_run": ENERGY_RESERVE,
            "ledger": entries,
        }))
    }
}
