//! Storage-backed device-wide model usage budget for every model request.

use crate::settings::Settings;
use ant3_plugin_api::model::{ModelPurpose, TokenUsage};
use ant3_plugin_host::{BudgetReservation, GlobalBudgetBlock, GlobalModelBudget};
use ant3_storage::Database;
use ant3_storage::error::PResult;
use serde_json::{Map, Value, json};

#[derive(Default)]
struct ReservationBook {
    requests: i64,
    tokens: i64,
}

#[derive(Clone)]
pub struct GlobalBudgetGuard {
    database: Database,
    gate: std::sync::Arc<std::sync::Mutex<ReservationBook>>,
}

impl GlobalBudgetGuard {
    pub fn new(database: Database) -> Self {
        Self {
            database,
            gate: std::sync::Arc::new(std::sync::Mutex::new(ReservationBook::default())),
        }
    }
}

fn purpose_name(purpose: ModelPurpose) -> &'static str {
    match purpose {
        ModelPurpose::Execution => "execution",
        ModelPurpose::Summary => "summary",
        ModelPurpose::Routing => "routing",
        ModelPurpose::Title => "title",
        ModelPurpose::Learning => "learning",
        ModelPurpose::Compaction => "compaction",
        ModelPurpose::Probe => "probe",
    }
}

impl GlobalBudgetGuard {
    fn check_locked(
        &self,
        purpose: ModelPurpose,
        book: &ReservationBook,
    ) -> std::result::Result<(), GlobalBudgetBlock> {
        let settings = match self
            .database
            .settings_rows()
            .and_then(|rows| Settings::from_rows(&rows))
        {
            Ok(settings) => settings,
            Err(error) => {
                eprintln!("Global model budget settings unavailable: {error}");
                return Err(GlobalBudgetBlock {
                    wake_at_ms: ant3_storage::now().saturating_add(5_000),
                    used_tokens: 0,
                    limit_tokens: 0,
                    limit_requests: 0,
                    used_requests: 0,
                    window_seconds: 5,
                    purpose,
                });
            }
        };
        let budget = settings.global_budget;
        if budget.max_tokens <= 0 && budget.max_requests <= 0 {
            return Ok(());
        }
        let window_ms = budget.window_seconds.max(1).saturating_mul(1000);
        let now = ant3_storage::now();
        let since = now.saturating_sub(window_ms);
        let rows = match self.database.global_model_usage_since(since) {
            Ok(rows) => rows,
            Err(error) => {
                eprintln!("Global model budget usage unavailable: {error}");
                return Err(GlobalBudgetBlock {
                    wake_at_ms: now.saturating_add(5_000),
                    used_tokens: 0,
                    limit_tokens: budget.max_tokens,
                    used_requests: 0,
                    limit_requests: budget.max_requests,
                    window_seconds: 5,
                    purpose,
                });
            }
        };
        let rows_tokens = rows
            .iter()
            .fold(0i64, |sum, row| sum.saturating_add(row.tokens.max(0)));
        let rows_requests = rows.len() as i64;
        let used_tokens = rows_tokens.saturating_add(book.tokens);
        let used_requests = rows_requests.saturating_add(book.requests);
        let over_persisted = (budget.max_tokens > 0 && rows_tokens >= budget.max_tokens)
            || (budget.max_requests > 0 && rows_requests >= budget.max_requests);
        let token_over = budget.max_tokens > 0 && used_tokens >= budget.max_tokens;
        let request_over = budget.max_requests > 0 && used_requests >= budget.max_requests;
        if !token_over && !request_over {
            return Ok(());
        }
        if !over_persisted {
            // Only in-flight reservations exceed the cap; retry shortly rather than
            // parking until the window boundary.
            return Err(GlobalBudgetBlock {
                wake_at_ms: now.saturating_add(5_000),
                used_tokens,
                limit_tokens: budget.max_tokens,
                used_requests,
                limit_requests: budget.max_requests,
                window_seconds: budget.window_seconds,
                purpose,
            });
        }
        let mut remaining_tokens = used_tokens;
        let mut remaining_requests = used_requests;
        let mut wake_at_ms = now.saturating_add(window_ms.max(1));
        for row in &rows {
            remaining_tokens = remaining_tokens.saturating_sub(row.tokens);
            remaining_requests -= 1;
            wake_at_ms = row.at.saturating_add(window_ms).max(now.saturating_add(1));
            let tokens_ok = budget.max_tokens <= 0 || remaining_tokens < budget.max_tokens;
            let requests_ok = budget.max_requests <= 0 || remaining_requests < budget.max_requests;
            if tokens_ok && requests_ok {
                break;
            }
        }
        let wake_at_ms = if book.requests > 0 {
            wake_at_ms.min(now.saturating_add(30_000)).max(now.saturating_add(1_000))
        } else {
            wake_at_ms
        };
        Err(GlobalBudgetBlock {
            wake_at_ms,
            used_tokens,
            limit_tokens: budget.max_tokens,
            used_requests,
            limit_requests: budget.max_requests,
            window_seconds: budget.window_seconds,
            purpose,
        })
    }

    fn record_locked(&self, purpose: ModelPurpose, usage: Option<&TokenUsage>) {
        let settings = self
            .database
            .settings_rows()
            .and_then(|rows| Settings::from_rows(&rows))
            .unwrap_or_default();
        let window_ms = settings
            .global_budget
            .window_seconds
            .max(1)
            .saturating_mul(1000);
        let keep_ms = window_ms.max(24 * 60 * 60 * 1000);
        let now = ant3_storage::now();
        let cutoff = now.saturating_sub(keep_ms);
        let tokens = usage.map_or(0, |usage| {
            usage
                .input
                .saturating_add(usage.output)
                .min(i64::MAX as u64) as i64
        });
        if let Err(error) = self.database.append_global_model_usage(
            now,
            purpose_name(purpose),
            tokens,
            usage.is_none(),
            cutoff,
        ) {
            eprintln!("Cannot record global model usage: {error}");
        }
    }
}

struct GuardReservation {
    guard: GlobalBudgetGuard,
    purpose: ModelPurpose,
    reserved_tokens: i64,
    done: bool,
}

impl BudgetReservation for GuardReservation {
    fn commit(mut self: Box<Self>, usage: Option<&TokenUsage>) {
        self.done = true;
        let mut book = self.guard.gate.lock().unwrap_or_else(|error| error.into_inner());
        self.guard.record_locked(self.purpose, usage);
        book.requests -= 1;
        book.tokens = book.tokens.saturating_sub(self.reserved_tokens).max(0);
    }
}

impl Drop for GuardReservation {
    fn drop(&mut self) {
        if self.done {
            return;
        }
        let mut book = self.guard.gate.lock().unwrap_or_else(|error| error.into_inner());
        book.requests -= 1;
        book.tokens = book.tokens.saturating_sub(self.reserved_tokens).max(0);
    }
}

impl GlobalModelBudget for GlobalBudgetGuard {
    fn check(&self, purpose: ModelPurpose) -> std::result::Result<(), GlobalBudgetBlock> {
        let book = self.gate.lock().unwrap_or_else(|error| error.into_inner());
        self.check_locked(purpose, &book)
    }

    fn record(&self, purpose: ModelPurpose, usage: Option<&TokenUsage>) {
        let _book = self.gate.lock().unwrap_or_else(|error| error.into_inner());
        self.record_locked(purpose, usage);
    }

    fn reserve(
        &self,
        purpose: ModelPurpose,
        estimated_tokens: i64,
    ) -> std::result::Result<Option<Box<dyn BudgetReservation>>, GlobalBudgetBlock> {
        let mut book = self.gate.lock().unwrap_or_else(|error| error.into_inner());
        self.check_locked(purpose, &book)?;
        let reserved_tokens = estimated_tokens.clamp(0, i64::MAX);
        book.requests += 1;
        book.tokens = book.tokens.saturating_add(reserved_tokens);
        Ok(Some(Box::new(GuardReservation {
            guard: self.clone(),
            purpose,
            reserved_tokens,
            done: false,
        })))
    }
}

pub fn overview(database: &Database) -> PResult<Value> {
    let settings = Settings::from_rows(&database.settings_rows()?)?;
    let budget = &settings.global_budget;
    let window_ms = budget.window_seconds.max(1).saturating_mul(1000);
    let now = ant3_storage::now();
    let rows = database.global_model_usage_since(now.saturating_sub(window_ms))?;
    let mut by_purpose: Map<String, Value> = Map::new();
    let mut used_tokens = 0i64;
    let mut unknown_usage = 0i64;
    for row in &rows {
        used_tokens = used_tokens.saturating_add(row.tokens);
        if row.unknown_usage {
            unknown_usage = unknown_usage.saturating_add(1);
        }
        let entry = by_purpose
            .entry(row.purpose.clone())
            .or_insert_with(|| json!({"tokens":0,"requests":0,"unknown_usage":0}));
        entry["tokens"] = json!(
            entry["tokens"]
                .as_i64()
                .unwrap_or_default()
                .saturating_add(row.tokens)
        );
        entry["requests"] = json!(
            entry["requests"]
                .as_i64()
                .unwrap_or_default()
                .saturating_add(1)
        );
        if row.unknown_usage {
            entry["unknown_usage"] = json!(
                entry["unknown_usage"]
                    .as_i64()
                    .unwrap_or_default()
                    .saturating_add(1)
            );
        }
    }
    let requests = rows.len() as i64;
    let tokens_blocked = budget.max_tokens > 0 && used_tokens >= budget.max_tokens;
    let requests_blocked = budget.max_requests > 0 && requests >= budget.max_requests;
    Ok(json!({
        "max_tokens": budget.max_tokens,
        "max_requests": budget.max_requests,
        "window_seconds": budget.window_seconds,
        "used_tokens": used_tokens,
        "requests": requests,
        "unknown_usage": unknown_usage,
        "by_purpose": by_purpose,
        "blocked": tokens_blocked || requests_blocked,
    }))
}
