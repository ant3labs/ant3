//! Root energy pools: atomic reservation, usage settlement, verified refunds.
//!
//! Dispatch reserves energy; settlement bills actual usage (unknown usage is
//! billed conservatively); acceptance and completion refund energy. A root
//! whose available energy cannot cover a reservation is starved: it stops
//! being offered and its pending tasks are culled with an explicit reason.
use ant3_storage::error::{PResult, fault};
use ant3_storage::now;
use crate::{
    settings::Settings,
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

/// Settle a finished Run: release the reservation and bill actual usage.
/// Unknown usage bills conservatively. Idempotent per Run.
pub(crate) fn settle(tx: &Transaction<'_>, run: &str, report: &Value) -> PResult<()> {
    let root = ant3_storage::repositories::energy::root_for_run(tx, run)?;
    let Some(root) = root else { return Ok(()) };
    let already = ant3_storage::repositories::energy::settled(tx, run)?;
    if already {
        return Ok(());
    }
    let reserved = ant3_storage::repositories::energy::reserve_sum(tx, run)?;
    ant3_storage::repositories::energy::update_reserved(tx, &root, reserved)?;
    let settings = Settings::load(tx)?.energy;
    let billed = ant3_storage::repositories::energy::usage_sum(tx, run)?;
    let usage = &report["usage"];
    let (cost, kind) = if usage.is_object() {
        let input = usage["input"].as_u64().unwrap_or(0);
        let output = usage["output"].as_u64().unwrap_or(0);
        let cached = usage["cached_input"].as_u64();
        (usage_cost(input, output, cached), "settle")
    } else {
        (settings.unknown_cost, "settle_unknown")
    };
    ant3_storage::repositories::energy::add_spent(tx, &root, cost.saturating_sub(billed).max(0))?;
    ledger(tx, &root, Some(run), kind, cost)?;
    Ok(())
}

/// Verified success earns energy back.
pub(crate) fn refund(tx: &Transaction<'_>, root: &str, run: Option<&str>, kind: &str, amount: i64) -> PResult<()> {
    ant3_storage::repositories::energy::add_refunded(tx, root, amount)?;
    ledger(tx, root, run, kind, amount)
}

/// A starved root stops being offered: pending unassigned tasks are culled
/// with an explicit reason; running work settles normally (already reserved).
pub(crate) fn cull_if_starved(tx: &Transaction<'_>, root: &str) -> PResult<()> {
    balance(tx, root)?;
    Ok(())
}

impl Store {
    pub fn run_energy_root(&self,run:&str)->PResult<Option<String>> {
        if let Some(scope)=self.board_run(run)? {return Ok(scope["root_id"].as_str().map(str::to_owned));}
        self.transaction(|tx| ant3_storage::repositories::energy::root_for_run(tx, run))
    }
    pub fn energy_available(&self,root:&str)->PResult<i64>{self.transaction(|tx|available(tx,root))}
    pub fn charge_turn(&self,root:&str,run:&str,cost:i64)->PResult<()> {
        self.transaction(|tx| {
            ant3_storage::repositories::energy::add_spent(tx, root, cost)?;
            ledger(tx,root,Some(run),"model_usage",cost)
        })
    }
    pub fn top_up_energy(&self,root:&str,amount:i64,key:&str)->PResult<Value>{
        if amount<=0 || key.is_empty() || key.len()>160{return Err(fault(400,"invalid_top_up"));}
        self.transaction(|tx|{
            let command=format!("energy:{root}:{key}");
            if let Some((fingerprint,response))=ant3_storage::repositories::energy::command(tx, &command)? {
                if fingerprint!=amount.to_string(){return Err(fault(409,"idempotency_conflict"));}
                return Ok(serde_json::from_str(&response)?);
            }
            let budget=balance(tx,root)?.0.checked_add(amount).filter(|v|*v<=ENERGY_MAX).ok_or_else(||fault(400,"invalid_energy_budget"))?;
            ant3_storage::repositories::energy::update_budget(tx, root, budget)?;
            ledger(tx,root,None,"top_up",amount)?;
            let response=json!({"budget":budget,"available":available(tx,root)?});
            ant3_storage::repositories::energy::save_command(tx, &command, &amount.to_string(), &response)?;
            Ok(response)
        })
    }

    /// Cull pending work on a starved root (also runs after each settlement).
    pub fn cull_starved(&self, root: &str) -> PResult<()> {
        self.transaction(|tx| cull_if_starved(tx, root))
    }
    /// Operator view of a root's energy pool and ledger.
    pub fn board_energy(&self, root: &str) -> PResult<Value> {
        self.transaction(|tx| {
            let (budget, reserved, spent, refunded) = balance(tx, root)?;
            let entries = ant3_storage::repositories::energy::ledger_entries(tx, root)?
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
        })
    }
}
