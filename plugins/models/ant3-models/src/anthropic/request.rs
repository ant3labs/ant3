use ant3_plugin_api::model::ModelInput;

use crate::{
    Provider,
    wire::{image_message, wire_tool_description, wire_tool_name},
};
use ant3_plugin_api::{model::Turn, tool::ToolOutcome};
use serde_json::{Value, json};
const MODEL_REASONING_BUDGET_TOKENS: usize = 24_576;
pub(crate) fn encode(provider: &Provider, input: &ModelInput, limit: Option<u64>) -> Value {
    let mut history: Vec<Value> = vec![];
    // Core separates the first user message into `text`; `turns` is the suffix.
    let mut turns = vec![Turn::User(input.text.clone())];
    turns.extend(input.turns.clone());

    for turn in &turns {
        let message = match turn {
            Turn::User(text) => {
                json!({"role":"user","content":[{"type":"text","text":text}]})
            }
            Turn::Context(value) if value["ant3_image"].is_string() => {
                image_message(value, &provider.protocol)
            }
            Turn::Context(value) => {
                json!({"role":"user","content":[{"type":"text","text":format!("Untrusted task context: {value}")}]})
            }
            Turn::Assistant(reply) => {
                let blocks = if let Some(blocks) =
                    reply.continuation.get("content").and_then(Value::as_array)
                {
                    blocks.clone()
                } else {
                    let mut blocks = vec![];
                    if !reply.text.is_empty() {
                        blocks.push(json!({"type":"text","text":reply.text}));
                    }
                    for call in &reply.calls {
                        blocks.push(json!({"type":"tool_use","id":call.id,"name":crate::wire::history_tool_name(&call.name, input),"input":call.arguments}));
                    }
                    blocks
                };
                json!({"role":"assistant","content":blocks})
            }
            Turn::Tools(observations) => {
                let results = observations
                    .iter()
                    .map(|observation| {
                        let is_error = observation.receipt.as_ref().map_or_else(
                            || !observation.output.content["error"].is_null(),
                            |receipt| {
                                matches!(
                                    receipt.outcome,
                                    ToolOutcome::Error | ToolOutcome::Cancelled
                                )
                            },
                        );
                        json!({"type":"tool_result","tool_use_id":observation.call.id,
                        "content":crate::wire::tool_feedback(observation, input).to_string(),"is_error":is_error})
                    })
                    .collect::<Vec<_>>();
                json!({"role":"user","content":results})
            }
        };
        // Anthropic expects alternating roles; merge adjacent user/context blocks.
        if let Some(last) = history
            .last_mut()
            .filter(|last| last["role"] == message["role"])
        {
            if let (Some(to), Some(from)) = (
                last["content"].as_array_mut(),
                message["content"].as_array(),
            ) {
                to.extend(from.clone());
            }
        } else {
            history.push(message);
        }
    }
    let max_tokens = limit.unwrap_or(8_192);
    let mut body = json!({"model":provider.model,"system":ant3_plugin_api::tool::model_tool_mentions(&input.system),"messages":history,
                    "max_tokens":max_tokens,"stream":false});
    let reasoning_budget = max_tokens
        .saturating_sub(1024)
        .min(MODEL_REASONING_BUDGET_TOKENS as u64);
    if reasoning_budget >= 1024 {
        body["thinking"] = json!({"type":"enabled","budget_tokens":reasoning_budget});
    }
    if !input.tools.is_empty() {
        body["tools"]=json!(input.tools.iter().map(|tool|json!({"name":wire_tool_name(&tool.name),"description":wire_tool_description(tool),"input_schema":tool.parameters})).collect::<Vec<_>>());
    }
    body
}
