use ant3_plugin_api::{
    model::ModelReply,
    tool::{Call, Error, Result},
};

use crate::wire::{append_reasoning, parse_tool_arguments, required, tool_call_id, usage};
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
    if body["status"] != "completed" {
        return Err(if body["error"].is_object() {
            let mut error = crate::errors::stream_error(&body);
            error.details["provider_status"] = body["status"].clone();
            error
        } else {
            crate::errors::incomplete(&body, "response_body")
        });
    }
    let output = body["output"].as_array().ok_or_else(malformed)?;
    for item in output {
        match item["type"].as_str() {
            Some("function_call") => {
                if item["status"]
                    .as_str()
                    .is_some_and(|status| status != "completed")
                {
                    return Err(crate::errors::incomplete(&body, "incomplete_function_call"));
                }
                reply.calls.push(Call {
                    id: tool_call_id(item, "call_id")?,
                    name: required(item, "name")?,
                    arguments: parse_tool_arguments(&item["arguments"])?,
                });
            }
            Some("message") => {
                if let Some(content) = item["content"].as_array() {
                    for block in content {
                        if block["type"] == "refusal" {
                            return Err(crate::errors::refusal());
                        }
                        if block["type"] == "output_text" {
                            reply
                                .text
                                .push_str(block["text"].as_str().ok_or_else(malformed)?);
                        }
                    }
                }
            }
            Some("reasoning") => {
                if let Some(summary) = item["summary"].as_array() {
                    for block in summary {
                        if block["type"] == "summary_text" {
                            append_reasoning(
                                &mut reply.reasoning,
                                block["text"].as_str().unwrap_or_default(),
                            );
                        }
                    }
                }
            }
            _ => return Err(Error::new("unsupported_provider_output")),
        }
    }
    reply.continuation = json!({"output":output});
    reply.usage = usage(
        &body["usage"],
        "input_tokens",
        "output_tokens",
        body["usage"]["input_tokens_details"]["cached_tokens"].as_u64(),
    );
    Ok(reply)
}
