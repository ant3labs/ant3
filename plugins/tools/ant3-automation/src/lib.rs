use ant3_plugin_api::tool::*;
use ant3_plugin_api::{CancellationToken, StaticPlugin};
use serde_json::{Value, json};
use std::sync::Arc;

pub mod runtime;
pub mod schedule;

pub trait AutomationHost: Send + Sync {
    fn execute(&self, name: &str, args: Value) -> Result<Value>;
}

pub fn plugin(host: Arc<dyn AutomationHost>) -> StaticPlugin {
    let text = json!({"type":"string","minLength":1});
    let ms = json!({"type":"integer","minimum":1000,"maximum":31622400000i64});
    let rule = json!({"type":"object","description":"Exactly one trigger. at is RFC3339 with offset. file is an absolute file in a registered folder. calendar uses local HH:MM and ISO weekdays Monday=1.","additionalProperties":false,
        "minProperties":1,"maxProperties":1,"properties":{
        "at":text,"after_ms":ms,"every_ms":ms,"file":text,
        "calendar":{"type":"object","additionalProperties":false,"required":["time","timezone","weekdays"],"properties":{
            "time":text,"timezone":{"type":"string","description":"IANA zone, e.g. Asia/Shanghai"},
            "weekdays":{"type":"array","minItems":1,"maxItems":7,"items":{"type":"integer","minimum":1,"maximum":7}}
        }}
    }});
    let specs = [
        (
            "schedule.list",
            "List active and paused schedules with the current time and local zone. Pass id for full instructions.",
            false,
            json!({"id":text}),
            json!([]),
        ),
        (
            "schedule.change",
            "Create with rule and instructions. Update by id with only fields to replace. Pause, resume or cancel by id. Only on explicit user request.",
            true,
            json!({"action":{"type":"string","enum":["create","update","pause","resume","cancel"]},"id":text,"reminder":{"type":"boolean","description":"True for a personal reminder only. Delivers a notification and in-app todo without running an agent."},"title":text,"instructions":text,"acceptance":text,"rule":rule}),
            json!(["action"]),
        ),
    ];
    let tools = specs.into_iter().map(|(name,description,mutates,properties,required)| Arc::new(AutomationTool {
        host:host.clone(), spec:ToolSpec{name:name.into(),description:description.into(),mutates,
            parameters:json!({"type":"object","additionalProperties":false,"properties":properties,"required":required})}
    }) as Arc<dyn Tool>).collect::<Vec<_>>()
    ;
    StaticPlugin::from_tools("ant3-automation", tools)
}

struct AutomationTool {
    host: Arc<dyn AutomationHost>,
    spec: ToolSpec,
}

#[async_trait::async_trait]
impl Tool for AutomationTool {
    fn spec(&self) -> ToolSpec {
        self.spec.clone()
    }
    async fn execute(
        &self,
        context: &Context,
        mut args: Value,
        cancel: CancellationToken,
    ) -> Result<ToolOutput> {
        if cancel.is_cancelled() {
            return Err(Error::new("cancelled"));
        }
        if self.spec.mutates {
            let fields = args.as_object_mut().ok_or_else(|| Error::new("invalid_arguments"))?;
            if fields.contains_key("command_key") {
                return Err(Error::new("invalid_arguments"));
            }
            fields.insert("command_key".into(), json!(context.operation_key(&self.spec.name)));
        }
        let content = self.host.execute(&self.spec.name, args)?;
        Ok(ToolOutput {
            content,
            changed: self.spec.mutates,
        })
    }
}
