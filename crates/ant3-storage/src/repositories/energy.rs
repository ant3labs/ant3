//! SQL operations for board energy accounting.

use crate::{PResult, fault};
use rusqlite::{OptionalExtension as _, Transaction, params};
use serde_json::Value;

pub fn init(tx: &Transaction<'_>, root: &str, budget: i64) -> PResult<()> {
    tx.execute(
        "UPDATE board_tasks SET energy_budget=? WHERE id=? AND energy_budget IS NULL",
        params![budget, root],
    )?;
    Ok(())
}

pub fn balance(tx: &Transaction<'_>, root: &str) -> PResult<(i64, i64, i64, i64)> {
    tx.query_row(
        "SELECT energy_budget,energy_reserved,energy_spent,energy_refunded
         FROM board_tasks WHERE id=? AND energy_budget IS NOT NULL",
        [root],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
    )
    .optional()?
    .ok_or_else(|| fault(404, "energy_pool_not_found"))
}

pub fn root_for_run(tx: &Transaction<'_>, run: &str) -> PResult<Option<String>> {
    if let Some(root) = tx
        .query_row(
            "SELECT root_id FROM board_members WHERE run_id=?",
            [run],
            |row| row.get(0),
        )
        .optional()?
    {
        return Ok(Some(root));
    }
    Ok(tx
        .query_row(
            "SELECT t.root_id FROM board_verifications v JOIN board_tasks t ON t.id=v.task_id
             WHERE v.run_id=?",
            [run],
            |row| row.get(0),
        )
        .optional()?)
}

impl crate::Database {
    pub fn charge_turn(&self, root: &str, run: &str, cost: i64, at: i64) -> PResult<()> {
        self.immediate_transaction(|tx| {
            let (budget, reserved, spent, refunded) = balance(tx, root)?;
            add_spent(tx, root, cost)?;
            let available = budget + refunded - spent - reserved;
            if !crate::repositories::events::append_ledger_tx(
                tx,
                "board.energy_posted",
                root,
                Some(run),
                &serde_json::json!({"run_id":run,"kind":"model_usage","amount":cost,"available":available}),
                at,
            )? {
                return Err(crate::fault(409, "energy_already_settled"));
            }
            Ok(())
        })
    }

    pub fn top_up_energy(
        &self,
        root: &str,
        amount: i64,
        key: &str,
        max_budget: i64,
        at: i64,
    ) -> PResult<Value> {
        self.immediate_transaction(|tx| {
            let command_key = format!("energy:{root}:{key}");
            if let Some((fingerprint, response)) = command(tx, &command_key)? {
                if fingerprint != amount.to_string() {
                    return Err(crate::fault(409, "idempotency_conflict"));
                }
                return Ok(serde_json::from_str(&response)?);
            }
            let (budget, _, _, _) = balance(tx, root)?;
            let budget = budget
                .checked_add(amount)
                .filter(|value| *value <= max_budget)
                .ok_or_else(|| crate::fault(400, "invalid_energy_budget"))?;
            update_budget(tx, root, budget)?;
            let (_, reserved, spent, refunded) = balance(tx, root)?;
            let available = budget + refunded - spent - reserved;
            if !crate::repositories::events::append_ledger_tx(
                tx,
                "board.energy_posted",
                root,
                None,
                &serde_json::json!({"run_id":null,"kind":"top_up","amount":amount,"available":available}),
                at,
            )? {
                return Err(crate::fault(409, "energy_already_settled"));
            }
            let response = serde_json::json!({"budget":budget,"available":available});
            save_command(tx, &command_key, &amount.to_string(), &response)?;
            Ok(response)
        })
    }

    pub fn energy_view(&self, root: &str) -> PResult<(i64, i64, i64, i64, Vec<String>)> {
        self.transaction(|tx| {
            let (budget, reserved, spent, refunded) = balance(tx, root)?;
            let entries = ledger_entries(tx, root)?;
            Ok((budget, reserved, spent, refunded, entries))
        })
    }

    pub fn energy_root_for_run(&self, run: &str) -> PResult<Option<String>> {
        let connection = self.lock()?;
        if let Some(root) = connection
            .query_row(
                "SELECT root_id FROM board_members WHERE run_id=?",
                [run],
                |row| row.get(0),
            )
            .optional()?
        {
            return Ok(Some(root));
        }
        Ok(connection
            .query_row(
                "SELECT t.root_id FROM board_verifications v JOIN board_tasks t ON t.id=v.task_id WHERE v.run_id=?",
                [run],
                |row| row.get(0),
            )
            .optional()?)
    }

    pub fn energy_available(&self, root: &str) -> PResult<i64> {
        let connection = self.lock()?;
        let (budget, reserved, spent, refunded): (i64, i64, i64, i64) = connection
            .query_row(
                "SELECT energy_budget,energy_reserved,energy_spent,energy_refunded FROM board_tasks WHERE id=? AND energy_budget IS NOT NULL",
                [root],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .optional()?
            .ok_or_else(|| crate::fault(404, "energy_pool_not_found"))?;
        Ok(budget + refunded - spent - reserved)
    }
}

pub fn settled(tx: &Transaction<'_>, run: &str) -> PResult<bool> {
    Ok(tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM energy_entries WHERE run_id=?
             AND kind IN ('settle','settle_unknown'))",
        [run],
        |row| row.get(0),
    )?)
}

pub fn reserve_sum(tx: &Transaction<'_>, run: &str) -> PResult<i64> {
    Ok(tx.query_row(
        "SELECT coalesce(sum(amount),0) FROM energy_entries WHERE run_id=? AND kind='reserve'",
        [run],
        |row| row.get(0),
    )?)
}

pub fn usage_sum(tx: &Transaction<'_>, run: &str) -> PResult<i64> {
    Ok(tx.query_row(
        "SELECT coalesce(sum(amount),0) FROM energy_entries WHERE run_id=? AND kind='model_usage'",
        [run],
        |row| row.get(0),
    )?)
}

pub fn update_reserved(tx: &Transaction<'_>, root: &str, amount: i64) -> PResult<()> {
    tx.execute(
        "UPDATE board_tasks SET energy_reserved=max(0,energy_reserved-?) WHERE id=?",
        params![amount, root],
    )?;
    Ok(())
}

pub fn add_spent(tx: &Transaction<'_>, root: &str, amount: i64) -> PResult<()> {
    tx.execute(
        "UPDATE board_tasks SET energy_spent=energy_spent+? WHERE id=?",
        params![amount, root],
    )?;
    Ok(())
}

pub fn add_refunded(tx: &Transaction<'_>, root: &str, amount: i64) -> PResult<()> {
    tx.execute(
        "UPDATE board_tasks SET energy_refunded=energy_refunded+? WHERE id=?",
        params![amount, root],
    )?;
    Ok(())
}

pub fn update_budget(tx: &Transaction<'_>, root: &str, budget: i64) -> PResult<()> {
    tx.execute(
        "UPDATE board_tasks SET energy_budget=? WHERE id=?",
        params![budget, root],
    )?;
    Ok(())
}

pub fn command(tx: &Transaction<'_>, key: &str) -> PResult<Option<(String, String)>> {
    Ok(tx
        .query_row(
            "SELECT fingerprint,response FROM commands WHERE scope='platform' AND key=?",
            [key],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?)
}

pub fn save_command(
    tx: &Transaction<'_>,
    key: &str,
    fingerprint: &str,
    response: &Value,
) -> PResult<()> {
    tx.execute(
        "INSERT INTO commands(scope,key,fingerprint,response) VALUES('platform',?,?,?)",
        params![key, fingerprint, response.to_string()],
    )?;
    Ok(())
}

pub fn ledger_entries(tx: &Transaction<'_>, root: &str) -> PResult<Vec<String>> {
    let mut statement = tx.prepare(
        "SELECT json_object('run_id',run_id,'kind',kind,'amount',amount,
            'balance',balance,'created_at',created_at) FROM energy_entries
         WHERE root_id=? ORDER BY (ledger_order IS NULL) DESC,
            coalesce(ledger_order,seq) DESC LIMIT 100",
    )?;
    Ok(statement
        .query_map([root], |row| row.get(0))?
        .collect::<Result<Vec<_>, _>>()?)
}

pub fn settled_cost(tx: &Transaction<'_>, run: &str) -> PResult<Option<i64>> {
    Ok(tx.query_row(
        "SELECT amount FROM energy_entries WHERE run_id=? AND kind IN ('settle','settle_unknown')",
        [run], |row| row.get(0),
    ).optional()?)
}

pub fn split_usage(tx: &Transaction<'_>, root: &str) -> PResult<(Option<i64>, i64)> {
    Ok(tx.query_row(
        "SELECT (SELECT CAST(avg(e.amount) AS INTEGER) FROM energy_entries e
            JOIN board_members m ON m.run_id=e.run_id
            WHERE e.root_id=?1 AND e.kind='settle' AND e.amount>0
            AND e.created_at >= (SELECT created_at FROM board_tasks WHERE id=?1)),
            (SELECT count(*) FROM board_tasks WHERE root_id=?1 AND state IN ('running','pending','staged'))",
        [root], |row| Ok((row.get(0)?, row.get(1)?)),
    )?)
}

impl crate::Database {
    pub fn split_usage(&self, root: &str) -> PResult<(Option<i64>, i64)> {
        self.transaction(|tx| split_usage(tx, root))
    }
}
