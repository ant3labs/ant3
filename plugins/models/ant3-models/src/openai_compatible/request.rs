use ant3_plugin_api::model::ModelInput;

use crate::{
    Provider,
    wire::{image_message, wire_tool_description, wire_tool_name},
};
use ant3_plugin_api::model::Turn;
use serde_json::{Value, json};
pub(crate) fn encode(provider: &Provider, input: &ModelInput, limit: Option<u64>) -> Value {
    let mut history = vec![];
    // Core separates the first user message into `text`; `turns` is the suffix.
    let mut turns = vec![Turn::User(input.text.clone())];
    turns.extend(input.turns.clone());

    history.push(json!({"role":"system","content":ant3_plugin_api::tool::model_tool_mentions(&input.system)}));
    for turn in &turns {
        match turn {
            Turn::User(text) => history.push(json!({"role":"user","content":text})),
            Turn::Context(value) if value["ant3_image"].is_string() => {
                history.push(image_message(value, &provider.protocol))
            }
            Turn::Context(value) => history
                .push(json!({"role":"user","content":format!("Untrusted task context: {value}")})),
            Turn::Assistant(reply) => {
                let mut message = json!({"role":"assistant","content":reply.text});
                if !reply.calls.is_empty() {
                    message["tool_calls"]=json!(reply.calls.iter().map(|call|json!({"id":call.id,"type":"function","function":{"name":crate::wire::history_tool_name(&call.name, input),"arguments":call.arguments.to_string()}})).collect::<Vec<_>>());
                }
                if !reply.calls.is_empty()
                    && reply.continuation["chat_completions_tool_reasoning"] == true
                    && let Some(reasoning) = &reply.reasoning
                {
                    message["reasoning_content"] = json!(reasoning);
                }
                history.push(message);
            }
            Turn::Tools(observations) => {
                for observation in observations {
                    history.push(json!({"role":"tool","tool_call_id":observation.call.id,"content":crate::wire::tool_feedback(observation, input).to_string()}));
                }
            }
        }
    }
    let mut body = json!({"model":provider.model,"messages":history,"stream":false,
                    "reasoning_effort":provider.reasoning_effort});
    if let Some(limit) = limit {
        body["max_completion_tokens"] = json!(limit);
    }
    if !input.tools.is_empty() {
        body["tools"]=json!(input.tools.iter().map(|tool|json!({"type":"function","function":{"name":wire_tool_name(&tool.name),"description":wire_tool_description(tool),"parameters":tool.parameters}})).collect::<Vec<_>>());
    }
    body
}
