use ant3_plugin_api::tool::*;
use ant3_plugin_api::{CancellationToken, StaticPlugin};
use serde_json::{Value, json};
use std::sync::Arc;

pub trait SessionHost: Send + Sync {
    fn record_plan(&self, steps: &[Value]) -> Result<()>;
}

pub fn plugin(host: Arc<dyn SessionHost>) -> StaticPlugin {
    StaticPlugin::from_tools(
        "ant3-session",
        vec![
            Arc::new(Plan { host }),
            control_tool(ASK_TOOL),
            control_tool(WAIT_TOOL),
        ],
    )
}

struct Plan {
    host: Arc<dyn SessionHost>,
}

#[async_trait::async_trait]
impl Tool for Plan {
    fn spec(&self) -> ToolSpec {
        let string = json!({"type":"string","minLength":1});
        let (description, properties, required) = (
            "Replace the visible task plan at meaningful milestones. At most one step in progress.",
            json!({"steps":{"type":"array","minItems":1,"maxItems":12,"items":{"type":"object","properties":{"content":string,"status":{"type":"string","enum":["pending","in_progress","completed"]}},"required":["content","status"],"additionalProperties":false}}}),
            "steps",
        );
        ToolSpec {
            name: "session.plan.update".into(),
            description: description.into(),
            mutates: true,
            parameters: json!({"type":"object","properties":properties,"required":[required],"additionalProperties":false}),
        }
    }
    async fn execute(
        &self,
        _: &Context,
        args: Value,
        cancel: CancellationToken,
    ) -> Result<ToolOutput> {
        let invalid = || Error::new("invalid_arguments");
        if cancel.is_cancelled() {
            return Err(Error::new("cancelled"));
        }
        let content = {
            let steps = args["steps"].as_array().ok_or_else(invalid)?;
            if !(1..=12).contains(&steps.len())
                || steps
                    .iter()
                    .filter(|step| step["status"] == "in_progress")
                    .count()
                    > 1
                || steps.iter().any(|step| {
                    step["content"]
                        .as_str()
                        .is_none_or(|text| text.trim().is_empty() || text.len() > 512)
                        || !matches!(
                            step["status"].as_str(),
                            Some("pending" | "in_progress" | "completed")
                        )
                })
            {
                return Err(invalid());
            }
            self.host.record_plan(steps)?;
            json!({"updated":true})
        };
        Ok(ToolOutput {
            content,
            changed: true,
        })
    }
}

mod control;
pub use control::{
    ASK_TOOL, RUN_WAIT_MAX_SECONDS, RUN_WAIT_MIN_SECONDS, RUN_WAIT_REASON_CHARS, TimerWait,
    UserQuestion, WAIT_TOOL, control_tool,
};
