use crate::schedule::Schedule;
use ant3_plugin_api::Result;
use ant3_plugin_api::action::{ActionContext, ActionHandler};
use serde_json::{Value, json};
use std::sync::Arc;

pub trait ScheduleRuntime: Send + Sync {
    fn release_due(&self, at: i64) -> Result<usize>;
}

struct ScheduleTick {
    host: Arc<dyn ScheduleRuntime>,
}

#[async_trait::async_trait]
impl ActionHandler for ScheduleTick {
    async fn call(&self, context: ActionContext) -> Result<Value> {
        let host = self.host.clone();
        let at = context.now_ms;
        let released = tokio::task::spawn_blocking(move || host.release_due(at))
            .await
            .map_err(|_| "schedule_tick_join_failed".to_owned())??;
        Ok(json!({"released":released}))
    }
}

pub fn schedule_tick_handler(host: Arc<dyn ScheduleRuntime>) -> Arc<dyn ActionHandler> {
    Arc::new(ScheduleTick { host })
}

struct ScheduleParseMessage;

#[async_trait::async_trait]
impl ActionHandler for ScheduleParseMessage {
    async fn call(&self, context: ActionContext) -> Result<Value> {
        let text = context
            .input
            .get("text")
            .and_then(Value::as_str)
            .ok_or_else(|| "invalid_schedule_message".to_owned())?;
        match Schedule::from_message(text)? {
            Some((rule, instructions)) => Ok(json!({
                "schedule": serde_json::to_value(rule).map_err(|_| "invalid_task_schedule")?,
                "instructions": instructions,
            })),
            None => Ok(json!({"schedule":null})),
        }
    }
}

pub fn schedule_parse_message_handler() -> Arc<dyn ActionHandler> {
    Arc::new(ScheduleParseMessage)
}
