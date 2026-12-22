use ant3_plugin_api::{
    model::ModelReply,
    tool::{Call, Error, Result},
};

use crate::wire::{append_reasoning, required, usage};
use serde_json::Value;
pub(crate) fn decode(body: Value) -> Result<ModelReply> {
    let mut reply = ModelReply {
        text: String::new(),
        calls: vec![],
        usage: None,
        continuation: Value::Null,
        reasoning: None,
    };
    let malformed = || Error::new("provider_protocol_error");
    let choice = body["choices"]
        .as_array()
        .and_then(|v| v.first())
        .ok_or_else(malformed)?;
    let finish = choice["finish_reason"].as_str().ok_or_else(malformed)?;
    if !["stop", "tool_calls"].contains(&finish) {
        return Err(Error::new("provider_incomplete"));
    }
    let message = &choice["message"];
    if message["refusal"].as_str().is_some() {
        return Err(Error::new("provider_refusal"));
    }
    reply.text = message["content"].as_str().unwrap_or_default().into();
    append_reasoning(
        &mut reply.reasoning,
        message["reasoning_content"].as_str().unwrap_or_default(),
    );
    if let Some(calls) = message["tool_calls"].as_array() {
        for call in calls {
            reply.calls.push(Call {
                id: required(call, "id")?,
                name: required(&call["function"], "name")?,
                arguments: serde_json::from_str(
                    call["function"]["arguments"]
                        .as_str()
                        .ok_or_else(malformed)?,
                )
                .map_err(|_| Error::new("invalid_tool_json"))?,
            });
        }
    }
    reply.usage = usage(
        &body["usage"],
        "prompt_tokens",
        "completion_tokens",
        body["usage"]["prompt_tokens_details"]["cached_tokens"]
            .as_u64()
            .or_else(|| body["usage"]["prompt_cache_hit_tokens"].as_u64())
            .filter(|&hit| {
                body["usage"]["prompt_tokens"]
                    .as_u64()
                    .is_some_and(|n| hit <= n)
            }),
    );
    Ok(reply)
}
