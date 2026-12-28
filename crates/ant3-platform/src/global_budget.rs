//! Storage-backed device-wide model usage budget for every model request.

use crate::settings::Settings;
use ant3_plugin_api::model::{ModelPurpose, TokenUsage};
use ant3_plugin_host::{GlobalBudgetBlock, GlobalModelBudget};
use ant3_storage::Database;
use ant3_storage::error::PResult;
use serde_json::{Map, Value, json};

#[derive(Clone)]
pub struct GlobalBudgetGuard {
    database: Database,
}

impl GlobalBudgetGuard {
    pub fn new(database: Database) -> Self {
        Self { database }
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

impl GlobalModelBudget for GlobalBudgetGuard {
    fn check(&self, purpose: ModelPurpose) -> std::result::Result<(), GlobalBudgetBlock> {
        let settings = match self
            .database
            .settings_rows()
            .and_then(|rows| Settings::from_rows(&rows))
        {
            Ok(settings) => settings,
            Err(error) => {
                eprintln!("Global model budget settings unavailable: {error}");
                return Ok(());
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
                return Ok(());
            }
        };
        let used_tokens: i64 = rows.iter().map(|row| row.tokens).sum();
        let used_requests = rows.len() as i64;
        let token_over = budget.max_tokens > 0 && used_tokens >= budget.max_tokens;
        let request_over = budget.max_requests > 0 && used_requests >= budget.max_requests;
        if !token_over && !request_over {
            return Ok(());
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

    fn record(&self, purpose: ModelPurpose, usage: Option<&TokenUsage>) {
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
