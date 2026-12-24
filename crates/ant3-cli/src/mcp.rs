//! Outward MCP stdio adapter. No database or execution runtime is created here.
use crate::client::{ClientResult, Command, PlatformClient};
use ant3_plugin_api::{
    CancellationToken, Capability,
    tool::{self, Context, Error, Tool, ToolOutput, ToolRetry, ToolSpec},
};
use serde_json::{Value, json};
use std::sync::Arc;

pub fn tools(allow_write: bool) -> Vec<Value> {
    let id = json!({"type":"string","minLength":1,"maxLength":80});
    let text = json!({"type":"string","minLength":1});
    let key = json!({"type":"string","minLength":1,"maxLength":160,"description":"Stable idempotency key. Retry unknown outcomes with identical key and content."});
    let revision = json!({"type":"integer","minimum":1});
    let count = json!({"type":"integer","minimum":0,"maximum":256});
    let plan = json!({"type":"object","additionalProperties":false,"properties":{
        "preset_name":id,"preset_version":id,"count":{"type":"integer","minimum":1,"maximum":256},
        "mode":{"type":"string","enum":["finite","maintain"],"default":"finite"},
        "ttl_seconds":{"type":"integer","minimum":1,"maximum":ant3_server::contracts::FLEET_MAX_TTL_SECONDS},
        "parameters":{"type":"object","description":"Values validated against the selected Preset parameter schema."}
    },"required":["preset_name","preset_version","count"]});
    let preset = json!({"type":"object","additionalProperties":false,"properties":{
        "name":id,"version":id,"purpose":text,"objective":text,"instructions":text,
        "protocol":{"type":"string","enum":["openai-compatible","openai-responses","anthropic"]},
        "plugin":{"type":"object","additionalProperties":false,"properties":{"id":id,"version":id},"required":["id","version"]},
        "plugins":{"type":"array","maxItems":16,"items":{"type":"object","additionalProperties":false,"properties":{"id":id,"version":id},"required":["id","version"]}},
        "extends":{"type":"object","additionalProperties":false,"properties":{"name":id,"version":id},"required":["name","version"]},
        "parameters_schema":{"type":"object"},"parameter_defaults":{"type":"object"}
    },"required":["name","version"]});
    let entries = vec![
        (
            "operator.snapshot",
            "Inspect bounded platform state, capacity, implementation progress and model availability.",
            true,
            json!({}),
            vec![],
        ),
        (
            "operator.preset.list",
            "List immutable mother-agent Presets.",
            true,
            json!({}),
            vec![],
        ),
        (
            "operator.preset.publish",
            "Publish an immutable Preset version. Model configuration must already be available.",
            false,
            json!({"preset":preset}),
            vec!["preset"],
        ),
        (
            "operator.fleet.list",
            "List the latest 200 managed fleets.",
            true,
            json!({}),
            vec![],
        ),
        (
            "operator.fleet.create",
            "Accept fleet creation; receipt is not completion. Inspect operator.operation.read and operator.fleet.read.",
            false,
            json!({"plan":plan,"key":key}),
            vec!["plan", "key"],
        ),
        (
            "operator.fleet.read",
            "Inspect slots, generations, desired count, revision and recent operation receipts.",
            true,
            json!({"id":id}),
            vec!["id"],
        ),
        (
            "operator.fleet.scale",
            "Accept scale with current revision. Scale down drains accepted work; zero keeps a resumable group.",
            false,
            json!({"id":id,"count":count,"expected_revision":revision,"key":key}),
            vec!["id", "count", "expected_revision", "key"],
        ),
        (
            "operator.fleet.terminate",
            "Permanently stop fleet replenishment and drain its members. Inspect the operation for completion.",
            false,
            json!({"id":id,"expected_revision":revision,"key":key}),
            vec!["id", "expected_revision", "key"],
        ),
        (
            "operator.operation.read",
            "Inspect an asynchronous operation; accepted does not mean completed.",
            true,
            json!({"id":id}),
            vec!["id"],
        ),
        (
            "operator.instance.list",
            "List instances and their lifecycle state from the bounded snapshot.",
            true,
            json!({}),
            vec![],
        ),
        (
            "operator.instance.control",
            "Pause, resume, drain or terminate an instance. A maintain fleet replaces terminal members.",
            false,
            json!({"id":id,"action":{"type":"string","enum":["pause","resume","drain","terminate"]}}),
            vec!["id", "action"],
        ),
        (
            "operator.instance.session.read",
            "Read durable model messages and tool receipts for an instance.",
            true,
            json!({"id":id}),
            vec!["id"],
        ),
        (
            "operator.board.publish",
            "Publish one user request on the shared task board. The host derives the title and completion context.",
            false,
            json!({"input":{"type":"object","properties":{"text":text,"energy_budget":{"type":"integer"},"verification":{"type":"object"}},"required":["text"],"additionalProperties":false},"key":key}),
            vec!["input", "key"],
        ),
        (
            "operator.run.read",
            "Inspect execution state, output, request snapshot and tool receipts.",
            true,
            json!({"id":id}),
            vec!["id"],
        ),
        (
            "operator.run.cancel",
            "Cancel queued work or request cooperative cancellation of a running execution.",
            false,
            json!({"id":id}),
            vec!["id"],
        ),
        (
            "operator.message.list",
            "Read durable message envelopes using an ascending sequence cursor. Delivery and consumption are separate states.",
            true,
            json!({"after":{"type":"integer","minimum":0,"default":0},"limit":{"type":"integer","minimum":1,"maximum":100},"instance_id":id,"direction":{"type":"string","enum":["inbox","outbox"]}}),
            vec![],
        ),
        (
            "operator.message.read",
            "Inspect message content, host-owned provenance, delivery, consuming Run and unknown-outcome resolution.",
            true,
            json!({"id":id}),
            vec!["id"],
        ),
        (
            "operator.message.send",
            "Admit a durable operator message to an existing Agent; automatically queues a Run when ready and may incur model costs. Reuse the same key and body after timeout.",
            false,
            json!({"id":id,"key":key,"input":{"type":"object","properties":{"text":text,"correlation_id":id,"causation_id":id},"required":["text"],"additionalProperties":false}}),
            vec!["id", "input", "key"],
        ),
        (
            "operator.message.resolve",
            "Discard a pending message or resolve an unknown outcome with an operator note. Resolution does not undo effects or retry execution.",
            false,
            json!({"id":id,"key":key,"action":{"type":"string","enum":["discard","resolve"]},"note":text}),
            vec!["id", "action", "note", "key"],
        ),
        (
            "operator.event.list",
            "Read persisted events after a monotonic cursor. Advance to the last returned sequence.",
            true,
            json!({"after":{"type":"integer","minimum":0,"maximum":9223372036854775807i64,"default":0}}),
            vec![],
        ),
    ];
    entries.into_iter().filter(|(_,_,read,_,_)| allow_write || *read).map(|(name, description, read, properties, required)| json!({
        "name":name,"description":description,
        "inputSchema":{"type":"object","additionalProperties":false,"properties":properties,"required":required},
        "annotations":{"readOnlyHint":read,"destructiveHint":!read,"openWorldHint":!read}
    })).collect()
}

pub async fn serve(client: PlatformClient, allow_write: bool) -> ClientResult<()> {
    let tools = tools(allow_write)
        .into_iter()
        .map(|entry| {
            Capability::from_tool(Arc::new(OperatorTool {
                spec: ToolSpec {
                    name: entry["name"].as_str().expect("operator name").into(),
                    description: entry["description"]
                        .as_str()
                        .expect("operator description")
                        .into(),
                    parameters: entry["inputSchema"].clone(),
                    mutates: entry["annotations"]["readOnlyHint"] == false,
                },
                client: client.clone(),
                allow_write,
            }))
        })
        .collect();
    ant3_mcp::mcp::serve_operator_stdio(tools).await
}

struct OperatorTool {
    spec: ToolSpec,
    client: PlatformClient,
    allow_write: bool,
}

#[async_trait::async_trait]
impl Tool for OperatorTool {
    fn spec(&self) -> ToolSpec {
        self.spec.clone()
    }

    async fn execute(
        &self,
        _: &Context,
        arguments: Value,
        _: CancellationToken,
    ) -> tool::Result<ToolOutput> {
        let invalid =
            || Error::new("invalid_tool_arguments").before_execution(ToolRetry::CorrectArguments);
        let mut arguments = arguments.as_object().cloned().ok_or_else(invalid)?;
        let schema = &self.spec.parameters;
        let properties = schema["properties"]
            .as_object()
            .expect("operator properties");
        if arguments.keys().any(|key| !properties.contains_key(key))
            || schema["required"]
                .as_array()
                .expect("operator required fields")
                .iter()
                .any(|key| !arguments.contains_key(key.as_str().expect("operator field")))
        {
            return Err(invalid());
        }
        arguments.insert("tool".into(), self.spec.name.clone().into());
        let command: Command =
            serde_json::from_value(Value::Object(arguments)).map_err(|_| invalid())?;
        if !command.read_only() && !self.allow_write {
            return Err(
                Error::new("operator_write_disabled").before_execution(ToolRetry::DoNotRetry)
            );
        }
        let content = self
            .client
            .execute(command)
            .await
            .map_err(crate::client::mcp_error)?;
        // A control-plane acceptance receipt can precede the operation's effects.
        Ok(ToolOutput {
            content,
            changed: false,
        })
    }
}
