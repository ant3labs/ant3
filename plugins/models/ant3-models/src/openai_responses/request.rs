use ant3_plugin_api::model::ModelInput;

use crate::{
    Provider,
    wire::{image_message, strict_tool_schema, wire_tool_description, wire_tool_name},
};
use ant3_plugin_api::model::Turn;
use serde_json::{Value, json};
pub(crate) fn encode(provider: &Provider, input: &ModelInput, limit: Option<u64>) -> Value {
    let mut history = vec![];
    // Core separates the first user message into `text`; `turns` is the suffix.
    let mut turns = vec![Turn::User(input.text.clone())];
    turns.extend(input.turns.clone());

    for turn in &turns {
        match turn {
            Turn::User(text) => history.push(json!({"role":"user","content":text})),
            Turn::Context(value) if value["ant3_image"].is_string() => {
                history.push(image_message(value, &provider.protocol))
            }
            Turn::Context(value) => history
                .push(json!({"role":"user","content":format!("Untrusted task context: {value}")})),
            Turn::Assistant(reply) => {
                if let Some(items) = reply.continuation.get("output").and_then(Value::as_array) {
                    history.extend(items.clone());
                } else {
                    if !reply.text.is_empty() {
                        history.push(json!({"role":"assistant","content":reply.text}));
                    }
                    for call in &reply.calls {
                        history.push(json!({"type":"function_call","call_id":call.id,"name":crate::wire::history_tool_name(&call.name, input),"arguments":call.arguments.to_string()}));
                    }
                }
            }
            Turn::Tools(observations) => {
                for observation in observations {
                    history.push(json!({"type":"function_call_output","call_id":observation.call.id,"output":crate::wire::tool_feedback(observation, input).to_string()}));
                }
            }
        }
    }
    let mut body = json!({"model":provider.model,"instructions":ant3_plugin_api::tool::model_tool_mentions(&input.system),"input":history,
                    "stream":false,"store":false,"include":["reasoning.encrypted_content"],
                    "reasoning":{"effort":provider.reasoning_effort,"summary":"auto"}});
    if let Some(limit) = limit {
        body["max_output_tokens"] = json!(limit);
    }
    if !input.tools.is_empty() {
        body["tools"]=json!(input.tools.iter().map(|tool|json!({"type":"function","name":wire_tool_name(&tool.name),"description":wire_tool_description(tool),"parameters":tool.parameters,"strict":strict_tool_schema(&tool.parameters)})).collect::<Vec<_>>());
    }
    body
}
