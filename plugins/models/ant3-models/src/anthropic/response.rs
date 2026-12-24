use ant3_plugin_api::{
    model::ModelReply,
    tool::{Call, Error, Result},
};

use crate::wire::{append_reasoning, object_tool_arguments, required, tool_call_id, usage};
use serde_json::{Value, json};
pub(crate) fn decode(body: Value) -> Result<ModelReply> {
    let mut reply = ModelReply {
        text: String::new(),
        calls: vec![],
        usage: None,
        continuation: Value::Null,
        reasoning: None,
    };
    let malformed = || Error::new("provider_protocol_error");
    if ![Some("end_turn"), Some("tool_use"), Some("stop_sequence")]
        .contains(&body["stop_reason"].as_str())
    {
        return Err(crate::errors::incomplete_with_reason(
            &body, "message_stop", body["stop_reason"].as_str(),
        ));
    }
    let content = body["content"].as_array().ok_or_else(malformed)?;
    for block in content {
        match block["type"].as_str() {
            Some("text") => reply
                .text
                .push_str(block["text"].as_str().ok_or_else(malformed)?),
            Some("tool_use") => reply.calls.push(Call {
                id: tool_call_id(block, "id")?,
                name: required(block, "name")?,
                arguments: object_tool_arguments(&block["input"])?,
            }),
            Some("thinking") => append_reasoning(
                &mut reply.reasoning,
                block["thinking"].as_str().unwrap_or_default(),
            ),
            Some("redacted_thinking") => {}
            _ => return Err(Error::new("unsupported_provider_output")),
        }
    }
    reply.continuation = json!({"content":content});
    let u = &body["usage"];
    reply.usage = usage(
        u,
        "input_tokens",
        "output_tokens",
        u["cache_read_input_tokens"].as_u64(),
    );
    // Anthropic input_tokens excludes cache reads and cache writes.
    if let Some(usage) = &mut reply.usage {
        usage.input = usage
            .input
            .saturating_add(u["cache_read_input_tokens"].as_u64().unwrap_or(0))
            .saturating_add(u["cache_creation_input_tokens"].as_u64().unwrap_or(0));
    }
    Ok(reply)
}
